use crate::{Clip, Emitter, Mixer, Playback, VoiceId};
use openbve_formats::train::MotorTables;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sound {
    Run(i32),
    Flange(i32),
    Motor(i32),
    Joint(i32),
    Noise,
    Shoe,
}
pub type SoundBank = BTreeMap<Sound, Clip>;

#[derive(Default, Clone, Copy, Debug)]
pub struct AxleSound {
    pub run: i32,
    pub flange: i32,
    /// Unit front-minus-rear axle direction dotted with this axle's track side.
    pub side_dot: f64,
    pub cant_error: f64,
}
#[derive(Default, Clone, Copy, Debug)]
pub struct CarSoundState {
    pub emitter: Emitter,
    pub front: AxleSound,
    pub rear: AxleSound,
    /// True and perceived speed, in m/s.
    pub speed: f64,
    pub wheel_speed: f64,
    /// Signed motor acceleration and available power or service braking magnitude (m/s²).
    pub acceleration: f64,
    pub max_acceleration: f64,
    pub derailed: bool,
    /// TractionModel.ProvidesPower, independent of the current power notch.
    pub powered: bool,
    pub cylinder_fraction: f64,
}

impl CarSoundState {
    /// Train/BrakeSystem.cs. A stopped car has no shoe friction sound.
    pub fn shoe(self) -> Playback {
        let speed = self.speed.abs();
        let fade = if self.derailed {
            0.
        } else if speed < 5. / 3.6 {
            speed * speed * (1.5552 - 0.746496 * speed)
        } else if speed > 12.5 {
            1. / (1. + 0.1 * (speed - 12.5).powi(2))
        } else {
            1.
        };
        Playback {
            pitch: 1. + 1. / (speed + 1.),
            gain: self.cylinder_fraction * fade,
        }
    }
}

/// TrainBase.Physics.cs point/joint transient.
pub fn joint(speed: f64) -> Option<Playback> {
    let pitch = speed.abs() / 12.5;
    (pitch > 0.2).then_some(Playback {
        pitch,
        gain: (2. * pitch).min(1.),
    })
}

/// BVEMotorSound.Update selects one complete row per 0.2 km/h,
/// including its pitch and volume. Math.Round uses ties to even.
pub fn motors(
    tables: &MotorTables,
    wheel_speed: f64,
    acceleration: f64,
    maximum: f64,
) -> [Option<(i32, Playback)>; 2] {
    if acceleration == 0. {
        return [None, None];
    }
    let pair = if acceleration > 0. {
        [&tables.p1, &tables.p2]
    } else {
        [&tables.b1, &tables.b2]
    };
    let scale = if maximum == 0. {
        1.
    } else {
        (acceleration / maximum).abs().sqrt().sqrt()
    };
    pair.map(|table| {
        let last = table.len().checked_sub(1)?;
        let row = (wheel_speed.abs() * 18.).min(last as f64);
        let chosen = table.get(row.round_ties_even() as usize)?;
        if chosen.index < 0 {
            return None;
        }
        Some((
            chosen.index,
            Playback {
                pitch: f64::from(chosen.pitch),
                gain: scale * f64::from(chosen.gain),
            },
        ))
    })
}

#[derive(Default)]
pub struct CarAudio {
    state: CarSoundState,
    levels: BTreeMap<Sound, f64>,
    flange_pitch: f64,
    loops: BTreeMap<(Sound, usize), VoiceId>,
}
impl CarAudio {
    /// TrainManager/Car/Systems/{RunSounds,FlangeSounds}.cs.
    pub fn advance(&mut self, state: CarSoundState, dt: f64) {
        self.state = state;
        let dt = dt.max(0.);
        let desired = 0.5 + 0.04 * state.speed.abs();
        self.flange_pitch += (desired - self.flange_pitch).clamp(-dt, dt);
        let selected = [
            Sound::Run(state.front.run),
            Sound::Run(state.rear.run),
            Sound::Flange(state.front.flange),
            Sound::Flange(state.rear.flange),
        ];
        for key in selected {
            self.levels.entry(key).or_default();
        }
        self.levels.retain(|key, v| {
            let rate = if matches!(key, Sound::Run(_)) { 3. } else { 1. };
            *v = (*v + rate * if selected.contains(key) { dt } else { -dt }).clamp(0., 1.);
            *v > 0.
        });
    }

    pub fn run(&self, key: i32) -> Playback {
        let speed = if self.state.derailed {
            0.
        } else {
            self.state.speed.abs()
        };
        Playback {
            pitch: 0.04 * speed,
            gain: (0.36 * speed).min(1.)
                * self
                    .levels
                    .get(&Sound::Run(key))
                    .copied()
                    .unwrap_or_default(),
        }
    }

    pub fn flange(&self, key: i32) -> Playback {
        let (a, b) = (self.state.front, self.state.rear);
        let angle = a.side_dot.abs() + b.side_dot.abs();
        let cant = a.cant_error.abs() + b.cant_error.abs();
        let base = self.state.speed.powi(2) * (0.5 * angle * angle + 0.2 * cant * cant);
        Playback {
            pitch: self.flange_pitch,
            gain: base.min(0.75)
                * self
                    .levels
                    .get(&Sound::Flange(key))
                    .copied()
                    .unwrap_or_default(),
        }
    }

    /// Update all car loops without restarting samples on pitch or gain changes.
    /// The bank is shared by the consist and should remain stable during playback.
    pub fn update(
        &mut self,
        mixer: &mut Mixer,
        bank: &SoundBank,
        tables: &MotorTables,
        state: CarSoundState,
        dt: f64,
    ) {
        self.advance(state, dt);
        let mut old = std::mem::take(&mut self.loops);
        let mut active = BTreeMap::new();
        let mut request = |sound, layer, playback: Playback| {
            let Some(clip) = bank.get(&sound) else {
                return;
            };
            let key = (sound, layer);
            let audible = if matches!(sound, Sound::Motor(_)) {
                // Keep the loop phase through authored zero-volume rows.
                playback.pitch > 0.
            } else if old.contains_key(&key) {
                let min = if matches!(sound, Sound::Run(_) | Sound::Shoe) {
                    0.001
                } else {
                    0.0001
                };
                playback.pitch > 0.01 && playback.gain > min
            } else {
                playback.pitch > 0.02 && playback.gain > 0.01
            };
            if audible {
                let id = if let Some(id) = old.remove(&key) {
                    mixer.update(id, state.emitter, playback);
                    id
                } else {
                    let track = matches!(sound, Sound::Motor(_)).then_some(layer);
                    mixer.start(clip.clone(), state.emitter, playback, true, track)
                };
                active.insert(key, id);
            }
        };
        if state.powered {
            request(Sound::Noise, 0, Playback::default());
        }
        request(Sound::Shoe, 0, state.shoe());
        for &sound in self.levels.keys() {
            match sound {
                Sound::Run(i) => request(sound, 0, self.run(i)),
                Sound::Flange(i) => request(sound, 0, self.flange(i)),
                _ => {}
            }
        }
        for (layer, motor) in motors(
            tables,
            state.wheel_speed,
            state.acceleration,
            state.max_acceleration,
        )
        .into_iter()
        .enumerate()
        {
            if let Some((i, p)) = motor {
                // BVEMotorSound keeps separate sources for P1/P2 and B1/B2.
                request(
                    Sound::Motor(i),
                    layer + 2 * usize::from(state.acceleration < 0.),
                    p,
                );
            }
        }
        for id in old.into_values() {
            mixer.stop(id);
        }
        self.loops = active;
    }

    /// An explicit BVE5 point index suppresses the older run-index fallback.
    pub fn play_joint(
        &self,
        mixer: &mut Mixer,
        bank: &SoundBank,
        point: Option<i32>,
    ) -> Option<VoiceId> {
        let playback = joint(self.state.speed)?;
        let clip = match point {
            Some(i) => bank.get(&Sound::Joint(i)),
            None => bank
                .get(&Sound::Joint(self.state.front.run))
                .or_else(|| bank.get(&Sound::Joint(0))),
        }?;
        Some(mixer.play(clip.clone(), self.state.emitter, playback, false))
    }

    pub fn stop(&mut self, mixer: &mut Mixer) {
        for id in std::mem::take(&mut self.loops).into_values() {
            mixer.stop(id);
        }
    }
}
