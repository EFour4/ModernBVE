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
        if self.radius <= 0. || !level.is_finite() {
            return [0.; 2];
        }
        let offset = self.position - listener.position;
        let d = offset.length() / self.radius;
        let gain = level
            * if d < 2. {
                1. - d * d * (4. - d) / 16.
            } else {
                1. / d
            };
        let pan = offset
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

struct Voice {
    id: VoiceId,
    clip: Clip,
    emitter: Emitter,
    playback: Playback,
    looping: bool,
    cursor: f64,
    motor_layer: Option<usize>,
}

impl Voice {
    fn render(&mut self, listener: Listener, rate: u32, out: &mut [[f32; 2]], audible: bool) {
        let source = self.emitter;
        let offset = source.position - listener.position;
        let direction = offset.normalize_or_zero();
        let c = listener.sound_speed;
        // OpenAL radial Doppler with a subsonic cap for singular velocities.
        let radial = |v: DVec3| (c + direction.dot(v)).max(c * 0.01);
        let step = self.playback.pitch * self.clip.rate() as f64 / rate as f64
            * radial(listener.velocity)
            / radial(source.velocity);
        let [left, right] = source.stereo_gain(listener, self.playback.gain);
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
        if !audible {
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
        // Virtualize quiet voices while preserving loop phase and one-shot lifetimes.
        if self.voices.len() > self.limit {
            let gain = |v: &Voice| {
                v.emitter
                    .stereo_gain(listener, v.playback.gain)
                    .into_iter()
                    .sum::<f32>()
            };
            // A trailer cab can be tens of metres ahead of the first motor.
            // Keep one audible source for each BVE motor track when nearby
            // run, platform and plugin loops would crowd out the entire train.
            let mut reserved = 0;
            for track in 0..2 {
                if reserved == self.limit {
                    break;
                }
                let candidate = self.voices[reserved..]
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.motor_layer == Some(track) && gain(v) > 0.)
                    .max_by(|(_, a), (_, b)| gain(a).total_cmp(&gain(b)))
                    .map(|(i, _)| i);
                if let Some(i) = candidate {
                    self.voices.swap(reserved, reserved + i);
                    reserved += 1;
                }
            }
            self.voices[reserved..]
                .select_nth_unstable_by(self.limit - reserved, |a, b| gain(b).total_cmp(&gain(a)));
        }
        for (i, voice) in self.voices.iter_mut().enumerate() {
            let dst = if voice.motor_layer.is_some() && !motor.is_empty() {
                &mut *motor
            } else {
                &mut *out
            };
            voice.render(listener, self.rate, dst, i < self.limit);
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
