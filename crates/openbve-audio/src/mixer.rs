use crate::{AudioError, Clip};
use glam::DVec3;

/// Metres, metres per second, and the listener's world-space right vector.
#[derive(Clone, Copy, Debug)]
pub struct Listener {
    pub position: DVec3,
    pub velocity: DVec3,
    pub right: DVec3,
    pub sound_speed: f64,
}
impl Default for Listener {
    fn default() -> Self {
        Self {
            position: DVec3::ZERO,
            velocity: DVec3::ZERO,
            right: DVec3::X,
            sound_speed: 343.,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Emitter {
    pub position: DVec3,
    pub velocity: DVec3,
    pub radius: f64,
}
impl Default for Emitter {
    fn default() -> Self {
        Self {
            position: DVec3::ZERO,
            velocity: DVec3::ZERO,
            radius: 15.,
        }
    }
}

impl Emitter {
    /// Inverse distance attenuation and equal-power panning, shared by
    /// recorded clips and the live Track.MicSound monitor.
    pub fn stereo_gain(self, listener: Listener, level: f64) -> [f32; 2] {
        self.pan(
            listener,
            self.attenuate(self.position.distance(listener.position), level),
        )
    }

    fn attenuate(self, distance: f64, level: f64) -> f64 {
        if self.radius <= 0. || !level.is_finite() {
            return 0.;
        }
        let d = distance / self.radius;
        level
            * if d < 2. {
                1. - d * d * (4. - d) / 16.
            } else {
                1. / d
            }
    }

    fn pan(self, listener: Listener, gain: f64) -> [f32; 2] {
        let pan = (self.position - listener.position)
            .normalize_or_zero()
            .dot(listener.right.normalize_or_zero())
            .clamp(-1., 1.);
        [
            (gain * ((1. - pan) * 0.5).sqrt()) as f32,
            (gain * ((1. + pan) * 0.5).sqrt()) as f32,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    pub pitch: f64,
    pub gain: f64,
}
impl Default for Playback {
    fn default() -> Self {
        Self {
            pitch: 1.,
            gain: 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceId(u64);

#[derive(Clone)]
struct Voice {
    id: VoiceId,
    clip: Clip,
    emitter: Emitter,
    playback: Playback,
    looping: bool,
    cursor: f64,
    motor_layer: Option<usize>,
    gain: f64,
    distance_sq: f64,
}

impl Voice {
    fn render(&mut self, listener: Listener, rate: u32, out: &mut [[f32; 2]], gain: f64) {
        let source = self.emitter;
        let offset = source.position - listener.position;
        let direction = offset.normalize_or_zero();
        let c = listener.sound_speed;
        // OpenAL radial Doppler with a subsonic cap for singular velocities.
        let radial = |v: DVec3| (c + direction.dot(v)).max(c * 0.01);
        let step = self.playback.pitch * self.clip.rate() as f64 / rate as f64
            * radial(listener.velocity)
            / radial(source.velocity);
        let [left, right] = source.pan(listener, gain);
        if !step.is_finite()
            || step <= 0.
            || !left.is_finite()
            || !right.is_finite()
            || source.radius <= 0.
            || c <= 0.
        {
            return;
        }
        let samples = self.clip.samples();
        if gain <= 0. {
            self.cursor += step * out.len() as f64;
            if self.looping {
                self.cursor %= samples.len() as f64;
            }
            return;
        }
        for frame in out {
            let i = self.cursor as usize;
            let Some(&a) = samples.get(i) else {
                break;
            };
            let b =
                samples
                    .get(i + 1)
                    .copied()
                    .unwrap_or(if self.looping { samples[0] } else { 0. });
            let sample = a + (b - a) * self.cursor.fract() as f32;
            frame[0] += sample * left;
            frame[1] += sample * right;
            self.cursor += step;
            if self.looping {
                self.cursor %= samples.len() as f64;
            }
        }
    }
}

/// Cross-fed stereo reverb with damped feedback and two all-pass diffusers.
/// Damping, feedback and wet gain are fractions. Delay is a round trip.
#[derive(Clone, Copy, Debug)]
pub struct Tunnel {
    pub delay_seconds: f64,
    pub feedback: f32,
    pub wet: f32,
    pub damping: f32,
}
struct Echo {
    params: Tunnel,
    ring: Vec<[f32; 2]>,
    pos: usize,
    low: [f32; 2],
    diffusion: [[AllPass; 2]; 2],
}

struct AllPass {
    ring: Vec<f32>,
    pos: usize,
}
impl AllPass {
    fn new(len: usize) -> Self {
        Self {
            ring: vec![0.; len.max(1)],
            pos: 0,
        }
    }
    fn process(&mut self, x: f32) -> f32 {
        let y = self.ring[self.pos] - 0.5 * x;
        self.ring[self.pos] = x + 0.5 * y;
        self.pos = (self.pos + 1) % self.ring.len();
        y
    }
}
impl Echo {
    fn process(&mut self, frame: &mut [f32; 2]) {
        let p = self.params;
        let tap = &mut self.ring[self.pos];
        let delayed = *tap;
        for i in 0..2 {
            self.low[i] += (1. - p.damping) * (delayed[i] - self.low[i]);
            let mut diffuse = self.low[i];
            for stage in &mut self.diffusion[i] {
                diffuse = stage.process(diffuse);
            }
            tap[1 - i] = frame[i] + p.feedback * diffuse;
            frame[i] += p.wet * diffuse;
        }
        self.pos = (self.pos + 1) % self.ring.len();
    }
}

/// Deterministic headless stereo mixer. Floating point output has headroom above unity.
pub struct Mixer {
    limit: usize,
    log_clamp: f64,
    rate: u32,
    voices: Vec<Voice>,
    next: u64,
    echo: Option<Echo>,
}

impl Mixer {
    pub fn new(rate: u32) -> Result<Self, AudioError> {
        if rate == 0 || rate > 768000 {
            return Err(AudioError::Invalid);
        }
        Ok(Self {
            rate,
            voices: Vec::new(),
            limit: usize::MAX,
            log_clamp: -15.,
            next: 0,
            echo: None,
        })
    }
    pub fn set_tunnel(&mut self, params: Option<Tunnel>) -> Result<(), AudioError> {
        self.echo = if let Some(p) = params {
            if !(0.0..1.).contains(&p.feedback)
                || !(0.0..=1.).contains(&p.wet)
                || !(0.0..1.).contains(&p.damping)
                || !(0.0..=2.).contains(&p.delay_seconds)
                || p.delay_seconds == 0.
            {
                return Err(AudioError::Tunnel);
            }
            let len = (p.delay_seconds * self.rate as f64).round().max(1.) as usize;
            Some(Echo {
                params: p,
                ring: vec![[0.; 2]; len],
                pos: 0,
                low: [0.; 2],
                // Unequal path lengths spread reflections in time and stereo.
                diffusion: [[0.13, 0.19], [0.17, 0.23]]
                    .map(|pair| pair.map(|ratio| AllPass::new((ratio * len as f64) as usize))),
            })
        } else {
            None
        };
        Ok(())
    }
    pub fn set_voice_limit(&mut self, n: usize) {
        self.limit = n.max(1);
    }
    #[cfg(any(windows, test))]
    pub(crate) fn resume_at(&mut self, played: &[(VoiceId, f64)]) {
        for v in &mut self.voices {
            if let Some((_, cursor)) = played.iter().find(|(id, _)| *id == v.id) {
                v.cursor = *cursor;
            }
        }
        self.voices
            .retain(|v| v.looping || v.cursor < v.clip.samples().len() as f64);
    }
    pub fn voices(&self) -> usize {
        self.voices.len()
    }
    pub fn is_playing(&self, id: VoiceId) -> bool {
        self.voices.iter().any(|voice| voice.id == id)
    }
    pub fn play(
        &mut self,
        clip: Clip,
        emitter: Emitter,
        playback: Playback,
        looping: bool,
    ) -> VoiceId {
        self.start(clip, emitter, playback, looping, None)
    }

    pub(crate) fn start(
        &mut self,
        clip: Clip,
        emitter: Emitter,
        playback: Playback,
        looping: bool,
        motor_layer: Option<usize>,
    ) -> VoiceId {
        let id = VoiceId(self.next);
        self.next = self.next.wrapping_add(1);
        self.voices.push(Voice {
            id,
            clip,
            emitter,
            playback,
            looping,
            cursor: 0.,
            motor_layer,
            gain: 0.,
            distance_sq: 0.,
        });
        id
    }
    pub fn update(&mut self, id: VoiceId, emitter: Emitter, playback: Playback) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.emitter = emitter;
            v.playback = playback;
        }
    }
    pub fn stop(&mut self, id: VoiceId) {
        self.voices.retain(|v| v.id != id);
    }
    pub fn render(&mut self, listener: Listener, out: &mut [[f32; 2]]) {
        self.render_split(listener, out, &mut []);
    }
    /// Also meter the dry motor contribution, using the same voice
    /// selection, sample cursors and Doppler as the full stereo mix.
    pub fn render_with_motors<const N: usize>(
        &mut self,
        listener: Listener,
        out: &mut [[f32; 2]; N],
        motor: &mut [[f32; 2]; N],
    ) {
        self.render_split(listener, out, motor);
    }

    fn render_split(&mut self, listener: Listener, out: &mut [[f32; 2]], motor: &mut [[f32; 2]]) {
        out.fill([0.; 2]);
        motor.fill([0.; 2]);
        // Sounds.Update.cs ranks scalar source gain, independent of stereo
        // position. Adapt the distance penalty to the first excluded source.
        for voice in &mut self.voices {
            voice.distance_sq = voice.emitter.position.distance_squared(listener.position);
            voice.gain = voice
                .emitter
                .attenuate(voice.distance_sq.sqrt(), voice.playback.gain);
        }
        let mut penalty = 0.;
        if self.limit != usize::MAX {
            let mut target = -20.;
            if self.voices.len() > self.limit {
                let factor = self.log_clamp.exp();
                let score = |v: &Voice| {
                    if v.gain > 0. {
                        v.gain - factor * v.distance_sq
                    } else {
                        f64::NEG_INFINITY
                    }
                };
                let (_, cutoff, _) = self.voices.select_nth_unstable_by(self.limit, |a, b| {
                    score(b).total_cmp(&score(a)).then(a.id.0.cmp(&b.id.0))
                });
                if cutoff.gain > 0. {
                    target = if cutoff.distance_sq > 0. {
                        (cutoff.gain / cutoff.distance_sq).ln().clamp(-20., -1.)
                    } else {
                        -1.
                    };
                }
            }
            let change = 3. * out.len() as f64 / f64::from(self.rate);
            self.log_clamp += (target - self.log_clamp).clamp(-change, change);
            penalty = self.log_clamp.exp();
        }
        for (i, voice) in self.voices.iter_mut().enumerate() {
            let dst = if voice.motor_layer.is_some() && !motor.is_empty() {
                &mut *motor
            } else {
                &mut *out
            };
            let gain = if i < self.limit {
                (voice.gain - penalty * voice.distance_sq).max(0.)
            } else {
                0.
            };
            voice.gain = gain;
            voice.render(listener, self.rate, dst, gain);
        }
        for (frame, m) in out.iter_mut().zip(motor) {
            frame[0] += m[0];
            frame[1] += m[1];
        }
        self.voices
            .retain(|v| v.looping || v.cursor < (v.clip.samples().len() as f64));
        if let Some(echo) = &mut self.echo {
            for frame in out {
                echo.process(frame);
            }
        }
    }
}

/// Continue audible sources at their current cursor on the device clock.
/// Clips share immutable samples. No new triggers, mic input or echo replay.
#[derive(Default)]
pub(crate) struct LoopTail {
    voices: Vec<Voice>,
    listener: Listener,
    rate: u32,
    remaining: usize,
    volume: f32,
}

impl LoopTail {
    pub(crate) fn capture(&mut self, mixer: &Mixer, listener: Listener, volume: f32) {
        self.voices.clear();
        self.voices
            .extend(mixer.voices.iter().filter(|v| v.gain > 0.).cloned());
        self.listener = listener;
        self.volume = volume;
        self.rate = mixer.rate;
        // Bound continuation when a host freezes.
        self.remaining = mixer.rate as usize;
    }

    pub(crate) fn checkpoint(&self, into: &mut Vec<(VoiceId, f64)>) {
        into.clear();
        into.extend(self.voices.iter().map(|v| (v.id, v.cursor)));
    }

    pub(crate) fn render(&mut self, out: &mut [[f32; 2]]) -> bool {
        if self.remaining == 0
            || self
                .voices
                .iter()
                .all(|v| !v.looping && v.cursor >= v.clip.samples().len() as f64)
        {
            return false;
        }
        out.fill([0.; 2]);
        for voice in &mut self.voices {
            voice.render(self.listener, self.rate, out, voice.gain);
        }
        let fade = (self.rate / 50).max(1) as usize;
        for frame in out {
            let level = self.volume * (self.remaining.min(fade) as f32 / fade as f32);
            self.remaining = self.remaining.saturating_sub(1);
            frame[0] *= level;
            frame[1] *= level;
        }
        true
    }
}
