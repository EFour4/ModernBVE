//! One stereo block per simulation tick. Headless and desktop share this mixer.
use anyhow::{Context, Result};
use glam::DVec3;
use openbve_audio::{
    AxleSound, CarAudio, CarSoundState, Clip, Emitter, Listener, Mixer, Playback, Sound, SoundBank,
    VoiceId,
};
use openbve_formats::{
    cab::{SoundGroup, read_sound_cfg},
    route::{Event, Route},
    train::CarIndex,
    vfs::AssetVfs,
};
use openbve_math::{TrackDistance, TrackFollower};
use openbve_sim::{HZ, STEP, Train};
use std::{collections::BTreeMap, fs, path::Path};

const RATE: u32 = 48_000;
const BLOCK: usize = (RATE / HZ) as usize;

struct AtsSound {
    clip: Clip,
    last: i32,
    voice: Option<VoiceId>,
    looping: bool,
    gain: f64,
}

impl AtsSound {
    fn new(clip: Clip) -> Self {
        Self {
            clip,
            last: 0,
            voice: None,
            looping: false,
            gain: 1.,
        }
    }

    // TrainManager/SafetySystems/Plugin/{ProxyPlugin.cs:197–248,Plugin.SoundInstructions.cs}
    fn update(&mut self, mixer: &mut Mixer, emitter: Emitter, command: i32) {
        if command != self.last {
            let looping = (-9999..=0).contains(&command);
            if command == -10000 || command == 1 || looping && !self.looping {
                if let Some(id) = self.voice.take() {
                    mixer.stop(id);
                }
                self.looping = false;
            }
            if looping || command == 1 {
                self.gain = if looping {
                    f64::from(command + 10000) / 10000.
                } else {
                    1.
                };
                self.looping = looping;
                if self.voice.is_none() {
                    self.voice = Some(mixer.play(
                        self.clip.clone(),
                        emitter,
                        Playback {
                            pitch: 1.,
                            gain: self.gain,
                        },
                        looping,
                    ));
                }
            }
            self.last = if command == 1 { 2 } else { command };
        }
        if let Some(id) = self.voice {
            mixer.update(
                id,
                emitter,
                Playback {
                    pitch: 1.,
                    gain: self.gain,
                },
            );
        }
    }
}

#[derive(Default)]
struct RailSounds(Vec<(f64, i32, i32)>);
impl RailSounds {
    fn from_route(route: &Route) -> Self {
        let mut points: Vec<_> = route
            .events
            .iter()
            .filter_map(|event| match event.kind {
                Event::RailSounds { run, flange } => Some((event.position.0, run, flange)),
                _ => None,
            })
            .collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self(points)
    }

    fn axle(&self, follower: &TrackFollower, direction: DVec3) -> AxleSound {
        let count = self.0.partition_point(|p| p.0 <= follower.distance.0);
        let (_, run, flange) = self.0[..count].last().copied().unwrap_or_default();
        AxleSound {
            run,
            flange,
            side_dot: direction.dot(follower.orientation.side),
            cant_error: follower.cant_due_to_inaccuracy,
        }
    }
}

pub struct Soundscape {
    pub report: crate::assets::LoadReport,
    pub muted: bool,
    #[cfg(windows)]
    output: Option<openbve_rhi::desktop::StereoOutput>,
    pub peak: f32,
    pub samples: u64,
    mixer: Mixer,
    clips: SoundBank,
    cars: Vec<CarAudio>,
    rail: Option<RailSounds>,
    horn: Option<(Clip, f64)>,
    blow: bool,
    ats: BTreeMap<usize, AtsSound>,
    commands: Option<[i32; 256]>,
    listener: Option<DVec3>,
}

impl Soundscape {
    pub fn new(folder: Option<&Path>) -> Result<Self> {
        let mut scene = Self {
            report: Default::default(),
            #[cfg(windows)]
            output: None,
            muted: false,
            peak: 0.,
            samples: 0,
            mixer: Mixer::new(RATE)?,
            clips: SoundBank::new(),
            cars: Vec::new(),
            rail: None,
            horn: None,
            blow: false,
            ats: BTreeMap::new(),
            commands: None,
            listener: None,
        };
        let Some(folder) = folder else {
            return Ok(scene);
        };
        let cfg = read_sound_cfg(folder, None)?;
        let vfs = AssetVfs::new(folder)?;
        scene.report.warnings = cfg.warnings.clone();
        if cfg.bve2 {
            // SoundCfg.Bve2.cs registers Klaxon.wav only after Klaxon0.wav fails.
            for names in [
                &["Klaxon0.wav", "Klaxon.wav"][..],
                &["Klaxon1.wav"],
                &["Klaxon2.wav"],
            ] {
                for name in names {
                    if vfs.file(Path::new("."), name)?.0.is_file() {
                        break;
                    }
                    scene.report.missing.push((*name).to_owned());
                }
            }
        }
        let mut decode = |name: &str, required: bool| -> Result<Option<Clip>> {
            let path = vfs.file(Path::new("."), name)?.0;
            if !path.is_file() {
                if required {
                    scene.report.missing.push(name.to_owned());
                }
                return Ok(None);
            }
            let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
            Ok(Some(
                Clip::decode(bytes).with_context(|| format!("decoding {}", path.display()))?,
            ))
        };
        use SoundGroup::{Ats, Flange, Horn, Motor, Run};
        for group in [Run, Flange, Motor, Ats] {
            let Some(files) = cfg.files.get(&group) else {
                continue;
            };
            for (index, name) in files {
                let Ok(index) = index.parse::<i32>() else {
                    continue;
                };
                // SoundCfg.Ats.cs supplies six optional CarSound defaults.
                // A missing explicitly configured sound is a load diagnostic.
                let required = group != Ats
                    || cfg.blocks.iter().any(|b| {
                        matches!(b.section.as_str(), "ats" | "plugin")
                            && b.values.contains_key(&index.to_string())
                    });
                let Some(clip) = decode(name, required)? else {
                    continue;
                };
                let sound = match group {
                    Run => Sound::Run(index),
                    Flange => Sound::Flange(index),
                    Motor => Sound::Motor(index),
                    Ats => {
                        scene.ats.insert(index as usize, AtsSound::new(clip));
                        continue;
                    }
                    _ => continue,
                };
                scene.clips.insert(sound, clip);
            }
        }
        if let Some(name) = cfg.file(Horn, "primary") {
            scene.horn = decode(name, true)?.map(|clip| (clip, cfg.radius(Horn, "primary")));
        }
        Ok(scene)
    }

    #[cfg(windows)]
    pub fn connect(&mut self) {
        match openbve_rhi::desktop::StereoOutput::open() {
            Ok(output) => self.output = Some(output),
            Err(error) => eprintln!("Audio output unavailable: {error}"),
        }
    }

    pub fn horn(&mut self) {
        self.blow = true;
    }
    pub fn plugin(&mut self, sound: &[i32; 256]) {
        self.commands = Some(*sound);
    }

    pub fn tick(&mut self, t: &Train, route: &Route, listener: DVec3) -> Result<()> {
        let spec = t.specification();
        let rail = self
            .rail
            .get_or_insert_with(|| RailSounds::from_route(route));
        self.cars.resize_with(t.cars().len(), CarAudio::default);
        let mut ear = Listener {
            position: listener,
            velocity: self
                .listener
                .replace(listener)
                .map_or(DVec3::ZERO, |prev| (listener - prev) / STEP),
            ..Listener::default()
        };
        for (i, (car, audio)) in t.cars().iter().zip(&mut self.cars).enumerate() {
            let pose = t.render(CarIndex(i), 1.).context("missing audio car")?;
            let center = route.track.follow(pose.position, false)?;
            let velocity = center.orientation.direction * pose.speed;
            if !self.clips.is_empty() {
                let [rear, front] = car.axle_offsets();
                let follow = |offset: f64| {
                    route
                        .track
                        .follow(TrackDistance(pose.position.0 + offset), true)
                };
                let front = follow(front)?;
                let rear = follow(rear)?;
                let direction = (front.position.0 - rear.position.0).normalize_or_zero();
                let state = CarSoundState {
                    emitter: Emitter {
                        position: center.position.0,
                        velocity,
                        radius: 10.,
                    },
                    front: rail.axle(&front, direction),
                    rear: rail.axle(&rear, direction),
                    speed: pose.speed,
                    wheel_speed: car.perceived_speed,
                    acceleration: car.motor_acceleration,
                    max_acceleration: if car.motor_acceleration < 0. {
                        spec.motor_deceleration()
                    } else {
                        spec.maximum_acceleration() * spec.motor_multiplier()
                    },
                    derailed: car.roll.derailed,
                };
                audio.update(&mut self.mixer, &self.clips, &spec.motor, state, STEP);
            }
            if spec.cab.car.0 == i {
                let o = center.orientation;
                ear.right = o.side;
                if std::mem::take(&mut self.blow)
                    && let Some((clip, radius)) = &self.horn
                {
                    let position = center.position.0 + o.direction * (0.5 * spec.car.length);
                    self.mixer.play(
                        clip.clone(),
                        Emitter {
                            position,
                            velocity,
                            radius: *radius,
                        },
                        Playback::default(),
                        false,
                    );
                }
                let p = spec.cab.position;
                let emitter = Emitter {
                    position: center.position.0
                        + o.side * p.x
                        + o.up * p.y
                        + o.direction * (p.z + 1.),
                    velocity,
                    radius: 2.,
                };
                let commands = self.commands.take();
                for (index, slot) in &mut self.ats {
                    let command = commands
                        .as_ref()
                        .and_then(|c| c.get(*index))
                        .copied()
                        .unwrap_or(slot.last);
                    slot.update(&mut self.mixer, emitter, command);
                }
            }
        }
        let mut block = [[0.; 2]; BLOCK];
        self.mixer.render(ear, &mut block);
        #[cfg(windows)]
        if !self.muted
            && let Some(output) = &mut self.output
            && let Err(error) = output.submit(&block)
        {
            eprintln!("Audio output disconnected: {error}");
            self.output = None;
        }
        self.peak = block
            .iter()
            .flatten()
            .fold(self.peak, |peak, s| peak.max(s.abs()));
        self.samples += BLOCK as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bve2_default_horn_registration_counts_missing_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        assert_eq!(
            Soundscape::new(Some(folder.path()))?.report.missing.len(),
            4
        );
        fs::write(
            folder.path().join("Klaxon0.wav"),
            include_bytes!("../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        assert_eq!(
            Soundscape::new(Some(folder.path()))?.report.missing.len(),
            2
        );
        Ok(())
    }

    #[test]
    fn sound_cfg_resolves_indexed_clips_and_horn_from_train_folder() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let wav =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../openbve-audio/tests/fixtures/tone.wav");
        fs::copy(wav, folder.path().join("tone.wav"))?;
        fs::write(
            folder.path().join("sound.cfg"),
            "Version 1.0\n[Run]\n1 = tone.wav\n[Flange]\n2 = tone.wav\n[Motor]\n3 = tone.wav\n[Ats]\n7 = tone.wav\n[Horn]\nPrimary = tone.wav\n",
        )?;
        let scene = Soundscape::new(Some(folder.path()))?;
        for key in [Sound::Run(1), Sound::Flange(2), Sound::Motor(3)] {
            assert!(scene.clips.contains_key(&key));
        }
        assert!(scene.horn.is_some());
        assert!(scene.ats.contains_key(&7));
        Ok(())
    }

    #[test]
    fn ats_commands_change_volume_without_retriggering_the_loop() -> Result<()> {
        let mut mixer = Mixer::new(RATE)?;
        let mut slot = AtsSound::new(Clip::mono(RATE, vec![1.; BLOCK])?);
        let mut out = [[0.; 2]; BLOCK];
        let mut sample = |command| {
            slot.update(&mut mixer, Emitter::default(), command);
            mixer.render(Listener::default(), &mut out);
            out[0][0]
        };
        assert_eq!(sample(0), 0.); // LastSound starts at zero in ProxyPlugin.
        let half = sample(-5000);
        assert!(half > 0.);
        assert_eq!(sample(0), 2. * half);
        assert_eq!(sample(2), 2. * half);
        assert_eq!(sample(-10000), 0.);
        assert_eq!(sample(1), 2. * half);
        assert_eq!(sample(2), 0.);
        Ok(())
    }

    #[test]
    fn primary_horn_reaches_listener_at_rest() -> Result<()> {
        let mut scene = Soundscape::new(None)?;
        scene.horn = Some((Clip::mono(RATE, vec![0.5; BLOCK])?, 5.));
        scene.horn();
        let route = openbve_formats::route::parse_route(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sound.csv"),
            "With Track\n0,.Pitch 0\n200,.Pitch 0",
            1,
        )?;
        let train = Train::new(
            openbve_formats::train::parse_train_dat(
                "OPENBVE\n#ACCELERATION\n3.6,3.6,36,72,2\n#PERFORMANCE\n3.6\n#BRAKE\n2\n#HANDLE\n0\n1\n8\n#CAR\n40\n1\n30\n0\n20\n1",
            )?,
            100.,
            0.,
        )?;
        scene.tick(&train, &route, DVec3::Z * 100.)?;
        assert!(scene.peak > 0.);
        assert_eq!(scene.samples, BLOCK as u64);
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }
}
