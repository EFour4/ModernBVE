//! Device ownership stays on one polling thread. Store already mixed blocks
//! (including discrete triggers), so backpressure cannot disconnect voices.
use crate::{Listener, Mixer, mixer::LoopTail};
use std::{
    collections::VecDeque,
    fmt::Display,
    io,
    sync::{Arc, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
type Block<const N: usize> = [[f32; 2]; N];
struct State<const N: usize> {
    queue: VecDeque<Block<N>>,
    loops: LoopTail,
    played: Vec<(crate::mixer::VoiceId, f64)>,
    filled: usize,
    error: Option<String>,
    stop: bool,
    epoch: u64,
}
struct Shared<const N: usize>(Mutex<State<N>>);
impl<const N: usize> Shared<N> {
    fn lock(&self) -> MutexGuard<'_, State<N>> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}
pub struct OutputStream<const N: usize> {
    shared: Arc<Shared<N>>,
    worker: Option<JoinHandle<()>>,
}
impl<const N: usize> OutputStream<N> {
    /// Open, poll and release the endpoint on the worker. A full endpoint
    /// returns false, retaining the block until there is space. A failed
    /// write destroys the session before retrying the default device.
    pub fn spawn<S, E: Display>(
        open: impl Fn() -> Result<S, E> + Send + 'static,
        write: impl Fn(&mut S, &Block<N>) -> Result<bool, E> + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared(Mutex::new(State {
            queue: VecDeque::with_capacity(64),
            loops: LoopTail::default(),
            played: Vec::new(),
            filled: 0,
            error: None,
            stop: false,
            epoch: 0,
        })));
        let worker = thread::Builder::new().name("audio-output".into()).spawn({
            let shared = shared.clone();
            move || {
                let mut session = None;
                let mut pending = None;
                let mut retry = Instant::now();
                let mut epoch = 0;
                let mut loops = LoopTail::default();
                let mut filling = false;
                let mut next_loops = LoopTail::default();
                loop {
                    let mut latest = false;
                    let mut resumed = false;
                    {
                        let mut state = shared.lock();
                        if state.stop {
                            break;
                        }
                        if epoch != state.epoch {
                            epoch = state.epoch;
                            pending = None;
                            loops = LoopTail::default();
                            filling = false;
                        }
                        if pending.is_none() {
                            pending = state.queue.pop_front();
                            resumed = filling && pending.is_some();
                            latest = pending.is_some() && state.queue.is_empty();
                            if latest {
                                std::mem::swap(&mut next_loops, &mut state.loops);
                            }
                        }
                    }
                    // Render outside the producer lock. A full endpoint retains
                    // the exact pending PCM until it accepts the entire block.
                    if pending.is_none() {
                        let mut gap = [[0.; 2]; N];
                        filling = loops.render(&mut gap);
                        if filling {
                            pending = Some(gap);
                        }
                    } else if resumed && let Some(block) = pending.as_mut() {
                        let mut tail = [[0.; 2]; N];
                        if loops.render(&mut tail) {
                            let n = N.min(96);
                            for (i, sample) in block.iter_mut().take(n).enumerate() {
                                let t = (i + 1) as f32 / n as f32;
                                for (channel, old) in sample.iter_mut().zip(tail[i]) {
                                    *channel = *channel * t + old * (1. - t);
                                }
                            }
                        }
                        filling = false;
                    }
                    if latest {
                        std::mem::swap(&mut loops, &mut next_loops);
                    }
                    let now = Instant::now();
                    if now < retry {
                        thread::park_timeout(retry - now);
                        continue;
                    }
                    let result = match &mut session {
                        None => open().map(|device| {
                            session = Some(device);
                            false
                        }),
                        Some(device) => write(device, pending.as_ref().unwrap_or(&[[0.; 2]; N])),
                    };
                    match result {
                        Ok(true) => {
                            pending = None;
                            let mut state = shared.lock();
                            state.error = None;
                            if filling && state.epoch == epoch && state.queue.is_empty() {
                                loops.checkpoint(&mut state.played);
                                state.filled += 1;
                            }
                        }
                        Ok(false) => thread::park_timeout(Duration::from_millis(2)),
                        Err(error) => {
                            session = None;
                            let message = format!("Audio output unavailable (retrying): {error}");
                            let mut state = shared.lock();
                            if state.error.as_ref() != Some(&message) {
                                eprintln!("{message}");
                                state.error = Some(message);
                            }
                            retry = Instant::now() + Duration::from_millis(250);
                        }
                    }
                }
            }
        })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    /// Acknowledge only accepted blocks. Keep at least one fresh tick
    /// for the new controls and any triggers raised during catch-up.
    pub fn synchronize(&self, mixer: &mut Mixer, ticks: usize) -> usize {
        if ticks == 0 {
            return 0;
        }
        let mut state = self.shared.lock();
        if state.filled == 0 {
            return 0;
        }
        mixer.resume_at(&state.played);
        state.played.clear();
        std::mem::take(&mut state.filled).min(ticks - 1)
    }
    pub fn diagnostic(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }
    pub fn push(&self, block: Block<N>) {
        self.enqueue(block, None);
    }
    pub fn push_mix(&self, block: Block<N>, mixer: &Mixer, listener: Listener, volume: f32) {
        self.enqueue(block, Some((mixer, listener, volume)));
    }
    fn enqueue(&self, block: Block<N>, mix: Option<(&Mixer, Listener, f32)>) {
        let mut s = self.shared.lock();
        // A producer update supersedes a concurrent speculative fill.
        s.filled = 0;
        s.played.clear();
        if let Some((mixer, ear, gain)) = mix {
            s.loops.capture(mixer, ear, gain);
        } else {
            s.loops = LoopTail::default();
        }
        // More than half a second at 120 ticks/s. During accelerated
        // simulation discard stale PCM, keeping the newest complete mix.
        if s.queue.len() >= 64 {
            s.queue.pop_front();
        }
        s.queue.push_back(block);
        drop(s);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
    pub fn clear(&self) {
        let mut s = self.shared.lock();
        s.queue.clear();
        s.filled = 0;
        s.played.clear();
        s.loops = LoopTail::default();
        s.epoch = s.epoch.wrapping_add(1);
    }
}
impl<const N: usize> Drop for OutputStream<N> {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Clip, Emitter, Playback};

    #[test]
    fn speech_and_motor_resume_at_device_cursor() -> Result<(), Box<dyn std::error::Error>> {
        let mut m = Mixer::new(48000)?;
        let ear = Listener::default();
        let id = m.play(
            Clip::mono(48000, (0..1200).map(|i| i as f32 / 1200.).collect())?,
            Emitter::default(),
            Playback::default(),
            false,
        );
        let mut pcm = [[0.; 2]; 400];
        m.render(ear, &mut pcm);
        let mut tail = LoopTail::default();
        tail.capture(&m, ear, 1.);
        assert!(tail.render(&mut pcm));
        let mut cursors = Vec::new();
        tail.checkpoint(&mut cursors);
        m.resume_at(&cursors);
        let mut expected = pcm;
        assert!(tail.render(&mut expected));
        m.render(ear, &mut pcm);
        assert_eq!(pcm, expected);
        assert!(pcm[0][0] > 0.);
        assert!(!m.is_playing(id));
        assert!(!tail.render(&mut pcm));
        Ok(())
    }

    #[test]
    fn stalled_device_retries_same_loop_samples_and_flushes_on_pause()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::mpsc;
        let (send, receive) = mpsc::sync_channel(1);
        let (accept, capacity) = mpsc::channel();
        let output = OutputStream::<400>::spawn(
            || Ok::<(), &'static str>(()),
            move |_, pcm| {
                if capacity.try_recv().is_err() {
                    return Ok(false);
                }
                Ok(send.try_send(*pcm).is_ok())
            },
        )?;
        let mut mixer = Mixer::new(48000)?;
        let ear = Listener::default();
        mixer.play(
            Clip::mono(48000, vec![0.125, 0.25, 0.375])?,
            Emitter::default(),
            Playback::default(),
            true,
        );
        let mut pcm = [[0.; 2]; 400];
        mixer.render(ear, &mut pcm);
        output.push_mix(pcm, &mixer, ear, 1.);
        let read = || -> Result<Block<400>, Box<dyn std::error::Error>> {
            accept.send(())?;
            Ok(receive.recv_timeout(Duration::from_secs(2))?)
        };
        // A silent device poll can already be in progress when the
        // producer sends the very first block.
        let first = read()?;
        assert_eq!(if first[0][0] == 0. { read()? } else { first }, pcm);
        for _ in 0..4 {
            mixer.render(ear, &mut pcm);
            thread::sleep(Duration::from_millis(8));
            assert_eq!(read()?, pcm);
        }
        output.clear();
        let _ = read()?;
        assert!(read()?.iter().flatten().all(|v| *v == 0.));
        Ok(())
    }

    #[test]
    fn one_fps_keeps_loop_phase_without_repeating_discrete_triggers()
    -> Result<(), Box<dyn std::error::Error>> {
        // OpenBVE/Audio/Sounds.Update.cs:314 sets OpenAL looping per source.
        // 30 real ticks + 90 device-only ticks cover a stalled one-second frame.
        let mut mixer = Mixer::new(48000)?;
        let ear = Listener::default();
        let voice = mixer.play(
            Clip::mono(48000, vec![0.125, 0.25, 0.375])?,
            Emitter::default(),
            Playback::default(),
            true,
        );
        let mut pcm = [[0.; 2]; 400];
        for _ in 0..29 {
            mixer.render(ear, &mut pcm);
        }
        let trigger = mixer.play(
            Clip::mono(48000, vec![0.75; 1600])?,
            Emitter::default(),
            Playback::default(),
            false,
        );
        mixer.render(ear, &mut pcm);
        let mut loops = LoopTail::default();
        loops.capture(&mixer, ear, 0.5);
        assert!(mixer.is_playing(trigger));
        for _ in 0..90 {
            let mut fill = [[0.; 2]; 400];
            assert!(loops.render(&mut fill));
            mixer.render(ear, &mut pcm);
            assert!(fill.iter().any(|f| f[0] > 0.));
            for (a, b) in fill.iter().zip(pcm) {
                assert_eq!(*a, b.map(|v| v * 0.5));
            }
        }
        assert!(!mixer.is_playing(trigger));
        mixer.stop(voice);
        loops.capture(&mixer, ear, 1.);
        assert!(!loops.render(&mut pcm));
        Ok(())
    }
}
