//! Device ownership stays on one polling thread. Store already mixed blocks
//! (including discrete triggers), so backpressure cannot disconnect voices.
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
                loop {
                    {
                        let mut state = shared.lock();
                        if state.stop {
                            break;
                        }
                        if epoch != state.epoch {
                            epoch = state.epoch;
                            pending = None;
                        }
                        if pending.is_none() {
                            pending = state.queue.pop_front();
                        }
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
                            shared.lock().error = None;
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
    pub fn diagnostic(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }
    pub fn push(&self, block: Block<N>) {
        let mut s = self.shared.lock();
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
