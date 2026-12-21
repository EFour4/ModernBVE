//! One stereo block per simulation tick. Headless and desktop share this mixer.
mod announcements;
mod cab;
mod microphone;
mod motor;
mod platform;
#[cfg(test)]
mod platform_tests;
mod points;
mod supervision;
mod traffic;
pub(crate) mod world;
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
use openbve_plugin_host::Horn;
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
            last: -10000,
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

// TrainManager/Train/Horn.cs. A legacy horn is a one-shot, except for
// music which toggles on each press. Multipart horns sustain while held.
struct HornSound {
    kind: Horn,
    radius: f64,
    start: Option<Clip>,
    sustain: Clip,
    end: Option<Clip>,
    held: bool,
    voice: Option<VoiceId>,
}

impl HornSound {
    fn multipart(&self) -> bool {
        self.start.is_some() || self.end.is_some()
    }

    fn trigger(&mut self, mixer: &mut Mixer, pressed: bool) {
        if self.held == pressed {
            return;
        }
        self.held = pressed;
        // tick() supplies the current car transform before the first render.
        let play = |mixer: &mut Mixer, clip: &Clip, looping| {
            mixer.play(
                clip.clone(),
                Emitter::default(),
                Playback::default(),
                looping,
            )
        };
        if self.multipart() {
            if let Some(id) = self.voice.take() {
                mixer.stop(id);
            }
            let clip = if pressed { &self.start } else { &self.end };
            self.voice = clip.as_ref().map(|clip| play(mixer, clip, false));
        } else if pressed {
            let toggle = self.kind == Horn::Music;
            if toggle && let Some(id) = self.voice.take() {
                mixer.stop(id);
            } else {
                self.voice = Some(play(mixer, &self.sustain, toggle));
            }
        }
    }

    fn update(&mut self, mixer: &mut Mixer, position: DVec3, velocity: DVec3) {
        let emitter = Emitter {
            position,
            velocity,
            radius: self.radius,
        };
        if let Some(id) = self.voice.filter(|&id| mixer.is_playing(id)) {
            mixer.update(id, emitter, Playback::default());
        } else if self.held && self.multipart() {
            self.voice = Some(mixer.play(self.sustain.clone(), emitter, Playback::default(), true));
        } else {
            self.voice = None;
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
    continued: usize,
    volume: f32,
    #[cfg(windows)]
    output: Option<openbve_audio::OutputStream<BLOCK>>,
    #[cfg(not(windows))]
    output: Option<openbve_rhi::desktop::StereoOutput>,
    output_error: Option<String>,
    pub peak: f32,
    pub samples: u64,
    mixer: Mixer,
    clips: SoundBank,
    interior: bool,
    levels: motor::Levels,
    cars: Vec<CarAudio>,
    requested: openbve_sim::Controls,
    safety: openbve_sim::Controls,
    cab: cab::Cab,
    rail: Option<RailSounds>,
    points: points::Points,
    pa: announcements::Announcements,
    platform: platform::Platform,
    traffic: traffic::TrafficAudio,
    world: world::Sources,
    mic: microphone::Monitor,
    supervision: supervision::Alerts,
    uncouple_clips: [Option<(Clip, openbve_formats::cab::SupervisionSound)>; 2],
    pending_cut: Option<openbve_sim::CouplerEnd>,
    horns: Vec<HornSound>,
    requests: [Option<Clip>; 3],
    request_slot: Option<usize>,
    doors: [[Option<Clip>; 2]; 2],
    door_targets: [bool; 2],
    door_voices: Vec<[Option<VoiceId>; 2]>,
    ats: BTreeMap<usize, AtsSound>,
    commands: std::collections::VecDeque<[i32; 256]>,
    camera_right: DVec3,
    track_camera: bool,
}

impl Soundscape {
    pub fn new(folder: Option<&Path>) -> Result<Self> {
        let mut scene = Self {
            report: Default::default(),
            output: None,
            output_error: None,
            muted: false,
            continued: 0,
            volume: 1.,
            peak: 0.,
            samples: 0,
            mixer: Mixer::new(RATE)?,
            clips: SoundBank::new(),
            interior: false,
            levels: Default::default(),
            cars: Vec::new(),
            requested: Default::default(),
            safety: Default::default(),
            cab: Default::default(),
            rail: None,
            points: Default::default(),
            pa: Default::default(),
            mic: Default::default(),
            supervision: Default::default(),
            uncouple_clips: Default::default(),
            pending_cut: None,
            horns: Vec::new(),
            requests: Default::default(),
            request_slot: None,
            doors: Default::default(),
            door_targets: [false; 2],
            door_voices: Vec::new(),
            ats: BTreeMap::new(),
            platform: Default::default(),
            traffic: Default::default(),
            world: Default::default(),
            commands: Default::default(),
            camera_right: DVec3::X,
            track_camera: false,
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
        use SoundGroup::{Ats, Flange, Motor, Run, Switch};
        for group in [Run, Flange, Motor, Switch, Ats] {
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
                    Switch => Sound::Joint(index),
                    Ats => {
                        scene.ats.insert(index as usize, AtsSound::new(clip));
                        continue;
                    }
                    _ => continue,
                };
                scene.clips.insert(sound, clip);
            }
        }
        for (key, sound) in [("noise", Sound::Noise), ("shoe", Sound::Shoe)] {
            if let Some(name) = cfg.file(SoundGroup::Others, key)
                && let Some(clip) = decode(name, true)?
            {
                scene.clips.insert(sound, clip);
            }
        }
        for (slot, key) in scene.requests.iter_mut().zip(["stop", "pass", "ignored"]) {
            if let Some(name) = cfg.file(SoundGroup::RequestStop, key) {
                *slot = decode(name, true)?;
            }
        }
        scene.cab.load(&cfg, &mut decode)?;
        for (clips, keys) in scene
            .doors
            .iter_mut()
            .zip([["openleft", "openright"], ["closeleft", "closeright"]])
        {
            for (clip, key) in clips.iter_mut().zip(keys) {
                if let Some(name) = cfg.file(SoundGroup::Door, key) {
                    match decode(name, !cfg.bve2) {
                        Ok(sound) => *clip = sound,
                        Err(error) => scene.report.warnings.push(format!("Door {key}: {error:#}")),
                    }
                }
            }
        }
        // SoundCfg.Bve4.cs:185-245 and SoundCfg.Bve2.cs:35-51.
        let mut part = |key: &str| {
            let name = cfg.file(SoundGroup::Horn, key)?;
            match decode(name, true) {
                Ok(clip) => clip,
                Err(error) => {
                    scene.report.warnings.push(format!("Horn {key}: {error:#}"));
                    None
                }
            }
        };
        for (kind, key) in [
            (Horn::Primary, "primary"),
            (Horn::Secondary, "secondary"),
            (Horn::Music, "music"),
        ] {
            if let Some(sustain) = part(key) {
                scene.horns.push(HornSound {
                    kind,
                    radius: cfg.radius(SoundGroup::Horn, key),
                    start: part(&format!("{key}start")),
                    sustain,
                    end: part(&format!("{key}end")),
                    held: false,
                    voice: None,
                });
            }
        }
        match openbve_formats::cab::read_coupler_sounds(&vfs) {
            Ok(cues) => {
                for (slot, cue) in scene.uncouple_clips.iter_mut().zip(cues) {
                    if let Some(cue) = cue {
                        match decode(&cue.name, true) {
                            Ok(Some(clip)) => *slot = Some((clip, cue)),
                            Ok(None) => {}
                            Err(error) => scene
                                .report
                                .warnings
                                .push(format!("Coupler {}: {error}", cue.name)),
                        }
                    }
                }
            }
            Err(error) => scene
                .report
                .warnings
                .push(format!("Coupler sound.xml: {error}")),
        }
        scene
            .supervision
            .load(&vfs, &mut scene.report.warnings, decode);
        Ok(scene)
    }

    /// CarBase.DetermineDoorClosingSpeed averages both sides independently
    /// for each direction. Keep the deterministic nominal pitch of one.
    pub fn apply_preferences(&mut self, c: &crate::Config) {
        self.volume = f32::from(
            c.get("sound", "volume")
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(100)
                .min(100),
        ) / 100.;
        self.mixer.set_voice_limit(
            c.get("sound", "number")
                .and_then(|s| s.parse().ok())
                .unwrap_or(40)
                .clamp(16, 1024),
        );
    }
    pub fn configure_doors(&self, train: &mut Train) {
        for (clips, seconds) in self.doors.iter().zip([
            &mut train.doors.open_seconds,
            &mut train.doors.close_seconds,
        ]) {
            let mut lengths = clips
                .iter()
                .flatten()
                .map(|clip| clip.samples().len() as f64 / f64::from(clip.rate()));
            if let Some(first) = lengths.next() {
                *seconds = lengths
                    .next()
                    .map_or(first, |second| (first + second) * 0.5);
            }
        }
    }

    pub fn connect(&mut self) {
        self.output = None;
        self.output_error = None;
        #[cfg(windows)]
        let result = openbve_audio::OutputStream::spawn(
            || {
                openbve_rhi::desktop::StereoOutput::open()
                    .inspect(|device| {
                        crate::debug::info(
                            "audio",
                            format!(
                                "WASAPI endpoint {} shared PCM16 48000 Hz stereo",
                                device.endpoint_format
                            ),
                        )
                    })
                    .inspect_err(|e| {
                        crate::debug::log(crate::debug::Level::Warn, "audio", e.to_string())
                    })
            },
            |device, block| device.submit(block),
        );
        #[cfg(not(windows))]
        let result = openbve_rhi::desktop::StereoOutput::open();
        match result {
            Ok(output) => self.output = Some(output),
            Err(error) => self.output_error = Some(format!("Audio output unavailable: {error}")),
        }
    }
    pub fn diagnostic(&self) -> Option<String> {
        #[cfg(windows)]
        if let Some(output) = &self.output {
            return output.diagnostic();
        }
        self.output_error.clone()
    }
    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if self.muted {
            self.flush_output();
        }
    }

    #[cfg(windows)]
    pub fn synchronize(&mut self, ticks: usize) {
        self.continued = self
            .output
            .as_ref()
            .map_or(0, |o| o.synchronize(&mut self.mixer, ticks));
    }
    pub fn flush_output(&self) {
        #[cfg(windows)]
        if let Some(output) = &self.output {
            output.clear();
        }
    }

    pub fn horn(&mut self, which: Horn, pressed: bool) {
        if let Some(horn) = self.horns.iter_mut().find(|h| h.kind == which) {
            horn.trigger(&mut self.mixer, pressed);
        }
    }
    pub fn request_stop(&mut self, result: &openbve_sim::RequestResult) {
        use openbve_sim::RequestResult::*;
        self.request_slot = Some(match result {
            Stop(_) => 0,
            Pass(_) => 1,
            Ignored => 2,
        });
    }

    pub fn plugin(&mut self, sound: &[i32; 256]) {
        // Consume one complete 120 Hz reply per mix. A subsequent CONTINUE
        // cannot overwrite a pending PLAY, even during catch-up ticks.
        self.commands.push_back(*sound);
    }

    pub fn uncouple(&mut self, end: openbve_sim::CouplerEnd) {
        self.pending_cut = Some(end);
    }
    pub fn set_camera(&mut self, camera: crate::engine::Camera, right: DVec3) {
        self.set_interior(camera == crate::engine::Camera::Cab);
        self.track_camera = camera == crate::engine::Camera::Track;
        self.camera_right = right;
    }

    pub fn tick(&mut self, t: &Train, route: &Route, listener: DVec3) -> Result<()> {
        let spec = t.specification();
        self.cab_controls(t);
        let rail = self
            .rail
            .get_or_insert_with(|| RailSounds::from_route(route));
        let cut = self.pending_cut.take();
        if self.cars.len() > t.cars().len() {
            let count = self.cars.len() - t.cars().len();
            let removed = if cut == Some(openbve_sim::CouplerEnd::Front) {
                0..count
            } else {
                t.cars().len()..self.cars.len()
            };
            for mut audio in self.cars.drain(removed.clone()) {
                audio.stop(&mut self.mixer);
            }
            self.pa.detach(removed.clone(), &mut self.mixer);
            if self.points.cars.len() >= removed.end {
                for car in self.points.cars.drain(removed.clone()) {
                    car.stop(&mut self.mixer);
                }
            }
            for voice in self.door_voices.drain(removed).flatten().flatten() {
                self.mixer.stop(voice);
            }
        }
        self.cars.resize_with(t.cars().len(), CarAudio::default);
        self.door_voices.resize(t.cars().len(), [None; 2]);
        let targets = t.doors.target();
        let mut ear = Listener {
            position: listener,
            right: self.camera_right,
            ..Listener::default()
        };
        let has_points = self
            .clips
            .range(Sound::Joint(0)..=Sound::Joint(i32::MAX))
            .next()
            .is_some();
        for (i, (car, audio)) in t.cars().iter().zip(&mut self.cars).enumerate() {
            let pose = t.render(CarIndex(i), 1.).context("missing audio car")?;
            let center = route.track.follow(pose.position, false)?;
            let velocity = center.orientation.direction * pose.speed;
            // Sounds.Update.cs halves non-driver sources inside the cab.
            let scale = if self.interior && i != spec.cab.car.0 {
                0.5
            } else {
                1.
            };
            if cut.is_some() {
                // CarBase.cs plays the last retained coupler for either end.
                let joint = t.cars().len() - 1;
                for (owner, cue) in [joint, spec.cab.car.0]
                    .into_iter()
                    .zip(&self.uncouple_clips)
                {
                    if i == owner
                        && let Some((clip, cue)) = cue
                    {
                        let offset = if cue.has_position {
                            cue.position
                        } else {
                            -0.5 * spec.car.length * DVec3::Z
                        };
                        let emitter = Emitter {
                            position: center.position.0
                                + center.orientation.transform_vector(offset),
                            velocity,
                            radius: cue.radius * scale,
                        };
                        self.mixer
                            .play(clip.clone(), emitter, Playback::default(), false);
                    }
                }
            }
            for (side, &opening) in targets.iter().enumerate() {
                let voice = &mut self.door_voices[i][side];
                let emitter = Emitter {
                    position: center.position.0
                        + center.orientation.side * if side == 0 { -1.3 } else { 1.3 },
                    velocity,
                    radius: 5. * scale,
                };
                if self.door_targets[side] != opening {
                    if let Some(old) = voice.take() {
                        self.mixer.stop(old);
                    }
                    if let Some(clip) = &self.doors[usize::from(!opening)][side] {
                        *voice = Some(self.mixer.play(
                            clip.clone(),
                            emitter,
                            Playback::default(),
                            false,
                        ));
                    }
                } else if let Some(id) = *voice {
                    if self.mixer.is_playing(id) {
                        self.mixer.update(id, emitter, Playback::default());
                    } else {
                        *voice = None;
                    }
                }
            }
            let axles = car.axle_offsets().map(|offset| pose.position.0 + offset);
            let rails = car.axle_rails();
            self.cab.axle(&mut self.mixer, t, i, axles, rails);
            if i == spec.cab.car.0 {
                self.pa
                    .horn_tick(axles[1], rails[1], &mut self.horns, &mut self.mixer);
            }
            if !self.pa.is_empty() {
                self.pa.tick(
                    &mut self.mixer,
                    i,
                    axles,
                    rails,
                    Emitter {
                        position: center.position.0,
                        velocity,
                        radius: 15. * scale,
                    },
                    t.speed(),
                );
            }
            if !self.clips.is_empty() || (spec.cab.car.0 == i && !self.track_camera) {
                let [rear, front] = car.axle_offsets();
                let follow = |offset: f64| {
                    route
                        .track
                        .follow(TrackDistance(pose.position.0 + offset), true)
                };
                let front = follow(front)?;
                let rear = follow(rear)?;
                let direction = (front.position.0 - rear.position.0).normalize_or_zero();
                if spec.cab.car.0 == i && !self.track_camera {
                    // Moving a camera or switching cars isn't physical Doppler.
                    ear.velocity = if direction == DVec3::ZERO {
                        DVec3::Z
                    } else {
                        direction
                    } * pose.speed;
                }
                let state = CarSoundState {
                    emitter: Emitter {
                        position: center.position.0,
                        velocity,
                        radius: 10. * scale,
                    },
                    front: rail.axle(&front, direction),
                    rear: rail.axle(&rear, direction),
                    speed: pose.speed,
                    wheel_speed: car.perceived_speed,
                    acceleration: car.motor_acceleration,
                    max_acceleration: if car.motor_acceleration < 0. {
                        spec.performance.deceleration
                    } else {
                        spec.maximum_acceleration()
                    },
                    powered: car.is_motor_car(),
                    cylinder_fraction: if spec.pressure.service > 0. {
                        car.brake.pressures().cylinder / spec.pressure.service
                    } else {
                        0.
                    },
                    derailed: car.roll.derailed,
                };
                audio.update(&mut self.mixer, &self.clips, &spec.motor, state, STEP);
                if has_points {
                    let (sounds, hit) = self.points.front(route, i, rails[1], axles[1]);
                    let axle = Emitter {
                        position: front.position.0,
                        velocity,
                        radius: 5. * scale,
                    };
                    sounds.move_voices(&mut self.mixer, axle);
                    if hit
                        && let Some(playback) = openbve_audio::joint(t.speed())
                        && let Some(clip) = self
                            .clips
                            .get(&Sound::Joint(state.front.run))
                            .or_else(|| self.clips.get(&Sound::Joint(0)))
                    {
                        sounds.push(
                            self.mixer.play(clip.clone(), axle, playback, false),
                            playback,
                        );
                    }
                }
            }
            if spec.cab.car.0 == i {
                self.cab.mix(&mut self.mixer, t, &center, velocity);
                self.supervision.tick(&mut self.mixer, t, &center, velocity);
                let o = center.orientation;
                let position = center.position.0 + o.direction * (0.5 * spec.car.length);
                for horn in &mut self.horns {
                    horn.update(&mut self.mixer, position, velocity);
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
                if let Some(slot) = self.request_slot.take()
                    && let Some(clip) = &self.requests[slot]
                {
                    self.mixer
                        .play(clip.clone(), emitter, Playback::default(), false);
                }
                let commands = self.commands.pop_front();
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
        self.door_targets = targets;
        if self.continued > 0 {
            self.continued -= 1;
            return Ok(());
        }
        let mut block = [[0.; 2]; BLOCK];
        let mut motor = [[0.; 2]; BLOCK];
        self.mixer.render_with_motors(ear, &mut block, &mut motor);
        self.levels
            .observe(&motor, &block, t.speed(), self.muted, self.interior);
        self.mic.mix(ear, &mut block, self.muted);
        for v in block.iter_mut().flatten() {
            *v *= self.volume;
        }
        #[cfg(windows)]
        if !self.muted
            && let Some(output) = &self.output
        {
            output.push_mix(block, &self.mixer, ear, self.volume);
        }
        #[cfg(not(windows))]
        if !self.muted
            && let Some(output) = &mut self.output
            && let Err(error) = output.submit(&block)
        {
            self.output_error = Some(format!("Audio output disconnected: {error}"));
            self.output = None;
            self.mic.stop();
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
    fn installed_powered_consist_motor_pcm() -> Result<()> {
        use openbve_sim::{Controls, Driver, World};
        let Some(root) = std::env::var_os("MBVE_MOTOR_TRAIN") else {
            return Ok(());
        };
        for folder in std::env::split_paths(&root) {
            let dat = openbve_formats::train::read_train_dat(&folder.join("train.dat"), None)?;
            let consist = openbve_formats::train::read_extensions_cfg(
                &folder.join("extensions.cfg"),
                None,
                &dat,
            )?;
            let route = crate::demo_route()?;
            let mut world = World::new(&route);
            let mut scene = Soundscape::new(Some(&folder))?;
            scene.set_interior(true);
            scene.mixer.set_voice_limit(32);
            let cfg = read_sound_cfg(&folder, None)?;
            let mut brake_clip_expected = false;
            let id = world.add(
                Train::with_consist(dat, consist, 400., 5.)?,
                Driver::Manual(Controls {
                    power: 4,
                    ..Controls::default()
                }),
            );
            let mut traction = 0f64;
            let mut braking = 0f64;
            for tick in 0..8 * HZ {
                if tick == 3 * HZ {
                    world.set_driver(
                        id,
                        Driver::Manual(Controls {
                            brake: 6,
                            ..Controls::default()
                        }),
                    );
                }
                world.tick()?;
                let train = world.train(id).context("train")?;
                let eye = route
                    .track
                    .follow(TrackDistance(train.position()), false)?
                    .position
                    .0;
                let spec = train.specification();
                if tick >= 5 * HZ {
                    for car in train.cars().iter().filter(|c| c.motor_acceleration < 0.) {
                        let row = (car.perceived_speed.abs() * 18.).round_ties_even() as usize;
                        for track in [&spec.motor.b1, &spec.motor.b2] {
                            if let Some(e) = track.get(row).or_else(|| track.last()) {
                                brake_clip_expected |= e.index >= 0
                                    && e.pitch > 0.
                                    && e.gain > 0.
                                    && cfg.file(SoundGroup::Motor, &e.index.to_string()).is_some();
                            }
                        }
                    }
                }
                scene.tick(train, &route, eye)?;
                if (tick + 1).is_multiple_of(HZ) {
                    let level = scene.levels.last_motor_rms;
                    eprintln!(
                        "{} speed={:.2} motor RMS={level:.6} voices={}",
                        folder.display(),
                        train.speed(),
                        scene.mixer.voices()
                    );
                    if tick < 3 * HZ {
                        traction = traction.max(level);
                    } else if tick >= 5 * HZ
                        && train.cars().iter().any(|car| car.motor_acceleration < 0.)
                    {
                        braking = braking.max(level);
                    }
                }
            }
            assert!(traction > 0., "traction RMS {traction}");
            assert_eq!(braking > 0., brake_clip_expected, "braking RMS {braking}");
        }
        Ok(())
    }
    #[test]
    fn uncoupling_stops_removed_voices_and_fires_coupler_sounds_once() -> Result<()> {
        use openbve_sim::{Controls, CouplerEnd, Driver, World};
        let folder = tempfile::tempdir()?;
        let wav = include_bytes!("../../openbve-audio/tests/fixtures/tone.wav");
        fs::write(folder.path().join("break.wav"), wav)?;
        fs::write(
            folder.path().join("sound.xml"),
            "<openBVE><CarSounds><Coupler><Uncouple><FileName>break.wav</FileName></Uncouple><UncoupleCab><FileName>break.wav</FileName><Position>0,1,2</Position></UncoupleCab></Coupler></CarSounds></openBVE>",
        )?;
        let mut scene = Soundscape::new(Some(folder.path()))?;
        let mut dat = crate::demo_train()?;
        dat.car.motors = 1;
        dat.car.trailers = 1;
        let route = crate::demo_route()?;
        let mut world = World::new(&route);
        let train = Train::new(dat, 100., 0.)?;
        scene.tick(&train, &route, DVec3::ZERO)?;
        let stale = scene.mixer.play(
            Clip::decode(wav.to_vec())?,
            Emitter::default(),
            Playback::default(),
            true,
        );
        scene.door_voices[0][0] = Some(stale);
        let id = world.add(train, Driver::Manual(Controls::default()));
        world.uncouple(id, CarIndex(1), CouplerEnd::Front)?;
        scene.uncouple(CouplerEnd::Front);
        let player = world.train(id).context("player train")?;
        scene.tick(player, &route, DVec3::ZERO)?;
        assert!(!scene.mixer.is_playing(stale));
        assert_eq!(scene.mixer.voices(), 2);
        for _ in 0..HZ {
            scene.tick(player, &route, DVec3::ZERO)?;
        }
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }

    #[test]
    fn door_sound_durations_drive_open_and_close_independently() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let wav = include_bytes!("../../openbve-audio/tests/fixtures/tone.wav");
        fs::write(folder.path().join("left.wav"), wav)?;
        fs::write(
            folder.path().join("sound.cfg"),
            "Version 1.0\n[Door]\nOpen Left = left.wav\nClose Right = left.wav\n",
        )?;
        let mut scene = Soundscape::new(Some(folder.path()))?;
        let mut train = Train::new(crate::demo_train()?, 0., 0.)?;
        scene.configure_doors(&mut train);
        let clip = Clip::decode(wav.to_vec())?;
        let length = clip.samples().len() as f64 / f64::from(clip.rate());
        assert_eq!(train.doors.open_seconds, length);
        assert_eq!(train.doors.close_seconds, length);
        scene.doors[0][1] = Some(Clip::mono(2, vec![0.; 8])?);
        scene.configure_doors(&mut train);
        assert_eq!(train.doors.open_seconds, 0.5 * (length + 4.));
        assert_eq!(train.doors.close_seconds, length);
        train.open_doors(openbve_formats::route::Side::Left);
        let route = crate::demo_route()?;
        scene.tick(&train, &route, DVec3::ZERO)?;
        assert!(scene.peak > 0.);
        Ok(())
    }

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
        assert_eq!(scene.horns.len(), 1);
        assert_eq!(scene.horns[0].kind, Horn::Primary);
        assert!(scene.ats.contains_key(&7));
        Ok(())
    }

    #[test]
    fn secondary_and_music_have_independent_voices_without_primary() -> Result<()> {
        let folder = tempfile::tempdir()?;
        fs::write(
            folder.path().join("tone.wav"),
            include_bytes!("../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        fs::write(folder.path().join("broken.wav"), b"not a wav")?;
        fs::write(
            folder.path().join("sound.cfg"),
            "Version 1.0\n[Horn]\nPrimary=broken.wav\nSecondaryLoop=tone.wav\nMusic=tone.wav\n",
        )?;
        let mut scene = Soundscape::new(Some(folder.path()))?;
        assert!(
            scene
                .report
                .warnings
                .iter()
                .any(|s| s.contains("broken.wav"))
        );
        scene.horn(Horn::Primary, true);
        assert_eq!(scene.mixer.voices(), 0);
        scene.horn(Horn::Secondary, true);
        scene.horn(Horn::Secondary, false);
        assert_eq!(scene.mixer.voices(), 1); // one-shot survives key release
        scene.horn(Horn::Music, true);
        scene.horn(Horn::Music, true);
        scene.horn(Horn::Music, false);
        assert_eq!(scene.mixer.voices(), 2);
        let mut block = [[0.; 2]; BLOCK];
        for _ in 0..RATE as usize / BLOCK {
            scene.mixer.render(Listener::default(), &mut block);
        }
        assert_eq!(scene.mixer.voices(), 1); // music loops after secondary expires
        scene.horn(Horn::Music, true);
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }

    #[test]
    fn multipart_horn_plays_start_sustain_and_release_in_order() -> Result<()> {
        let mut mixer = Mixer::new(RATE)?;
        let mut horn = HornSound {
            kind: Horn::Secondary,
            radius: 30.,
            start: Some(Clip::mono(RATE, vec![0.125; BLOCK])?),
            sustain: Clip::mono(RATE, vec![0.25; BLOCK])?,
            end: Some(Clip::mono(RATE, vec![0.5; BLOCK])?),
            held: false,
            voice: None,
        };
        let mut block = [[0.; 2]; BLOCK];
        let mut sample = |pressed| {
            horn.trigger(&mut mixer, pressed);
            horn.update(&mut mixer, DVec3::ZERO, DVec3::ZERO);
            mixer.render(Listener::default(), &mut block);
            block[0][0]
        };
        let attack = sample(true);
        assert!(attack > 0.);
        assert_eq!(sample(true), 2. * attack);
        assert_eq!(sample(true), 2. * attack);
        assert_eq!(sample(false), 4. * attack);
        assert_eq!(sample(false), 0.);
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
        assert!(sample(0) > 0.); // A first-tick loop must start even without a preceding stop.
        let half = sample(-5000);
        assert!(half > 0.);
        assert_eq!(sample(0), 2. * half);
        assert_eq!(sample(2), 2. * half);
        assert_eq!(sample(-10000), 0.);
        assert_eq!(sample(1), 2. * half);
        assert_eq!(sample(2), 0.);
        Ok(())
    }

    // Use OPENBVE_WASAPI_STRESS=1 on a Windows workstation to exercise
    // the default endpoint without requiring audio hardware in CI.
    #[cfg(windows)]
    #[test]
    fn workstation_wasapi_reload() -> Result<()> {
        if std::env::var_os("OPENBVE_WASAPI_STRESS").is_none() {
            return Ok(());
        }
        use std::{sync::mpsc, time::Duration};
        for cycle in 0..25 {
            let route = crate::demo_route()?;
            let train = Train::new(crate::demo_train()?, 100., 0.)?;
            let mut scene = Soundscape::new(None)?;
            let (tx, rx) = mpsc::sync_channel(1);
            scene.output = Some(openbve_audio::OutputStream::spawn(
                openbve_rhi::desktop::StereoOutput::open,
                move |device, pcm| {
                    let accepted = device.submit(pcm)?;
                    if accepted && pcm.iter().flatten().any(|v| v.abs() > 1. / 32767.) {
                        let _ = tx.try_send(());
                    }
                    Ok(accepted)
                },
            )?);
            std::thread::sleep(Duration::from_millis(if cycle == 0 { 2050 } else { 10 }));
            let wave = (0..BLOCK)
                .map(|i| 0.001 * (std::f32::consts::TAU * i as f32 * 4. / BLOCK as f32).sin())
                .collect();
            scene.mixer.play(
                Clip::mono(RATE, wave)?,
                Emitter {
                    position: DVec3::Z * 100.,
                    ..Default::default()
                },
                Playback::default(),
                true,
            );
            for _ in 0..4 {
                scene.tick(&train, &route, DVec3::Z * 100.)?;
            }
            rx.recv_timeout(Duration::from_secs(3))
                .with_context(|| format!("session {cycle}, {:?}", scene.diagnostic()))?;
            drop(scene);
        }
        eprintln!("25/25 default WASAPI sessions accepted nonzero PCM");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn reload_25_routes_through_shared_mode_with_device_loss() -> Result<()> {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicUsize, Ordering::SeqCst},
                mpsc,
            },
            time::Duration,
        };
        struct Endpoint(Arc<AtomicUsize>);
        impl Drop for Endpoint {
            fn drop(&mut self) {
                self.0.fetch_sub(1, SeqCst);
            }
        }
        let live = Arc::new(AtomicUsize::new(0));
        let mut passed = 0;
        for cycle in 0..25 {
            let rate = [44_100, 48_000, 96_000, 192_000, 88_200, 384_000][cycle % 6];
            let route = crate::demo_route()?;
            let train = Train::new(crate::demo_train()?, 100., 0.)?;
            let mut scene = Soundscape::new(None)?;
            let (send, recv) = mpsc::channel();
            let faults = AtomicUsize::new(0);
            scene.output = Some(openbve_audio::OutputStream::spawn(
                {
                    let live = live.clone();
                    move || {
                        assert_eq!(live.fetch_add(1, SeqCst), 0);
                        Ok(Endpoint(live.clone()))
                    }
                },
                move |_, pcm| {
                    std::thread::sleep(Duration::from_millis(1));
                    if pcm.iter().flatten().all(|v| *v == 0.) {
                        return Ok(true);
                    }
                    if cycle < 2 && faults.fetch_add(1, SeqCst) == 0 {
                        return Err(if cycle == 0 {
                            "DEVICE_INVALIDATED"
                        } else {
                            "BUFFER_ERROR"
                        });
                    }
                    // Simulated shared-mode endpoint consumes the fixed 48 kHz
                    // stream at the hardware clock. Observe the post-SRC signal.
                    let frames = BLOCK * rate / RATE as usize;
                    let peak = (0..frames)
                        .map(|j| pcm[j * RATE as usize / rate][0].abs())
                        .fold(0f32, f32::max);
                    let _ = send.send(peak);
                    Ok(true)
                },
            )?);
            std::thread::sleep(Duration::from_millis(if cycle == 0 { 2050 } else { 5 }));
            assert!(!scene.muted);
            scene.mixer.play(
                Clip::mono(RATE, vec![0.3; BLOCK])?,
                Emitter {
                    position: DVec3::Z * 100.,
                    ..Default::default()
                },
                Playback::default(),
                true,
            );
            for _ in 0..4 {
                scene.tick(&train, &route, DVec3::Z * 100.)?;
            }
            assert!(
                recv.recv_timeout(Duration::from_secs(3))? > 0.,
                "cycle {cycle}, {rate} Hz"
            );
            drop(scene);
            assert_eq!(live.load(SeqCst), 0);
            passed += 1;
        }
        assert_eq!(passed, 25);
        Ok(())
    }

    #[test]
    fn primary_horn_reaches_listener_at_rest() -> Result<()> {
        let mut scene = Soundscape::new(None)?;
        scene.horns.push(HornSound {
            kind: Horn::Primary,
            radius: 5.,
            start: None,
            sustain: Clip::mono(RATE, vec![0.5; BLOCK])?,
            end: None,
            held: false,
            voice: None,
        });
        scene.horn(Horn::Primary, true);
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
