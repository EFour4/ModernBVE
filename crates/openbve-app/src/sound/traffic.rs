//! Scripted TFO train audio (ScriptedTrain.cs, TrackFollowingObject.AI.cs,
//! BVEMotorSound.cs, RunSounds.cs, Doors.cs and Sounds.Update.cs).
//! Each active TFO car updates motor (power/brake tables), run, loop noise
//! and door cues in 3D space with interior cab radius halving and Doppler.
use super::*;
use openbve_formats::{route::RailId, train::MotorTables, vfs::combine_file};
use openbve_math::Orientation64;
use openbve_sim::traffic::TrafficState;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

/// Stop distant TFO loops once inverse-distance attenuation is below 2%.
const AUDIBLE_RANGE: f64 = 500.;

struct Bank {
    clips: SoundBank,
    doors: [[Option<Clip>; 2]; 2],
    motor: MotorTables,
    max_acceleration: f64,
    deceleration: f64,
}

impl Bank {
    fn has_audio(&self) -> bool {
        !self.clips.is_empty() || self.doors.iter().flatten().any(Option::is_some)
    }
}

struct CarSlot {
    offset: f64,
    axles: [f64; 2],
    motor: bool,
    audio: CarAudio,
    door_voices: [Option<VoiceId>; 2],
}

impl CarSlot {
    fn stop(&mut self, mixer: &mut Mixer) {
        self.audio.stop(mixer);
        for voice in &mut self.door_voices {
            if let Some(id) = voice.take() {
                mixer.stop(id);
            }
        }
    }
}

struct ServiceAudio {
    index: usize,
    bank: Arc<Bank>,
    cars: Vec<CarSlot>,
    length: f64,
    active: bool,
    door_targets: [bool; 2],
}

impl ServiceAudio {
    fn stop(&mut self, mixer: &mut Mixer) {
        for car in &mut self.cars {
            car.stop(mixer);
        }
        self.active = false;
        self.door_targets = [false; 2];
    }
}

#[derive(Default)]
pub(super) struct TrafficAudio {
    services: Vec<ServiceAudio>,
}

impl TrafficAudio {
    pub(super) fn load(
        &mut self,
        mixer: &mut Mixer,
        route: &Route,
        report: &mut crate::assets::LoadReport,
    ) {
        self.reset(mixer);
        self.services.clear();
        if route.settings.services.is_empty() {
            return;
        }
        let mut banks: HashMap<PathBuf, Option<Arc<Bank>>> = HashMap::new();
        let mut clips: HashMap<PathBuf, Option<Clip>> = HashMap::new();
        for (index, service) in route.settings.services.iter().enumerate() {
            let (mut dat, mut consist) = match service.rolling_stock() {
                Ok(stock) => stock,
                Err(error) => {
                    report
                        .warnings
                        .push(format!("TFO {}: {error}", service.directory.display()));
                    continue;
                }
            };
            let key = service
                .directory
                .canonicalize()
                .unwrap_or_else(|_| service.directory.clone());
            let bank = banks
                .entry(key)
                .or_insert_with(|| load_bank(&service.directory, &dat, &mut clips, report))
                .clone();
            let Some(bank) = bank else {
                continue;
            };
            if !bank.has_audio() {
                continue;
            }
            if service.reversed {
                consist.reverse(&mut dat);
            }
            let mut length = 0.;
            let mut cars = Vec::with_capacity(consist.cars.len());
            for car in consist.cars {
                let offset = -length - car.length * 0.5;
                cars.push(CarSlot {
                    offset,
                    axles: car.body.axles,
                    motor: car.motor,
                    audio: CarAudio::default(),
                    door_voices: [None; 2],
                });
                length += car.length + car.coupler.distances.iter().sum::<f64>() * 0.5;
            }
            if cars.is_empty() {
                continue;
            }
            self.services.push(ServiceAudio {
                index,
                bank,
                cars,
                length,
                active: false,
                door_targets: [false; 2],
            });
        }
        let bank_count = banks.values().flatten().count();
        let clip_count = clips.values().flatten().count();
        crate::debug::info(
            "audio",
            format!(
                "TFO audio: {} of {} services ({bank_count} banks, {clip_count} clips)",
                self.services.len(),
                route.settings.services.len(),
            ),
        );
    }

    pub(super) fn reset(&mut self, mixer: &mut Mixer) {
        for service in &mut self.services {
            service.stop(mixer);
        }
    }

    pub(super) fn tick(
        &mut self,
        mixer: &mut Mixer,
        rail: &RailSounds,
        states: &[Option<TrafficState>],
        route: &Route,
        listener: DVec3,
        interior: bool,
    ) {
        // Sounds.Update.cs halves non-driver sources inside the cab.
        let scale = if interior { 0.5 } else { 1. };
        for service in &mut self.services {
            let Some(spec) = route.settings.services.get(service.index) else {
                if service.active {
                    service.stop(mixer);
                }
                continue;
            };
            let Some(state) = states.get(service.index).copied().flatten() else {
                if service.active {
                    service.stop(mixer);
                }
                continue;
            };
            let Some(head) = follow_rail(route, state.rail, state.front.0) else {
                if service.active {
                    service.stop(mixer);
                }
                continue;
            };
            let reach = service.length + AUDIBLE_RANGE;
            if head.position.0.distance_squared(listener) > reach * reach {
                if service.active {
                    service.stop(mixer);
                }
                continue;
            }
            if !service.active {
                service.active = true;
                // Avoid spurious door chimes when jumping into an open dwell.
                service.door_targets = [
                    state.doors[0] > 0.05 && state.target[0],
                    state.doors[1] > 0.05 && state.target[1],
                ];
            }
            let bank = &service.bank;
            for car in &mut service.cars {
                let [a, b] = car.axles;
                let (Some(rear), Some(front)) = (
                    follow_rail(
                        route,
                        state.axle_rail(spec, car.offset + a),
                        state.front.0 + car.offset + a,
                    ),
                    follow_rail(
                        route,
                        state.axle_rail(spec, car.offset + b),
                        state.front.0 + car.offset + b,
                    ),
                ) else {
                    car.stop(mixer);
                    continue;
                };
                let mut direction = (front.position.0 - rear.position.0).normalize_or_zero();
                if direction == DVec3::ZERO {
                    direction = front.orientation.direction;
                }
                let mid = (front.position.0 + rear.position.0) * 0.5;
                let position = mid - direction * ((a + b) * 0.5);
                if position.distance_squared(listener) > AUDIBLE_RANGE * AUDIBLE_RANGE {
                    car.stop(mixer);
                    continue;
                }
                let velocity = direction * state.speed;
                let side_vec = Orientation64::from_direction_up(direction, DVec3::Y)
                    .map_or(front.orientation.side, |o| o.side);
                for (side, &opening) in state.target.iter().enumerate() {
                    let voice = &mut car.door_voices[side];
                    let emitter = Emitter {
                        position: position + side_vec * if side == 0 { -1.3 } else { 1.3 },
                        velocity,
                        radius: 5. * scale,
                    };
                    if service.door_targets[side] != opening {
                        if let Some(old) = voice.take() {
                            mixer.stop(old);
                        }
                        if let Some(clip) = &bank.doors[usize::from(!opening)][side] {
                            *voice =
                                Some(mixer.play(clip.clone(), emitter, Playback::default(), false));
                        }
                    } else if let Some(id) = *voice {
                        if mixer.is_playing(id) {
                            mixer.update(id, emitter, Playback::default());
                        } else {
                            *voice = None;
                        }
                    }
                }
                let acceleration = if car.motor { state.acceleration } else { 0. };
                let sound_state = CarSoundState {
                    emitter: Emitter {
                        position,
                        velocity,
                        radius: 10. * scale,
                    },
                    front: rail.axle(&front, direction),
                    rear: rail.axle(&rear, direction),
                    speed: state.speed,
                    wheel_speed: state.speed,
                    acceleration,
                    max_acceleration: if acceleration < 0. {
                        bank.deceleration
                    } else {
                        bank.max_acceleration
                    },
                    powered: car.motor,
                    cylinder_fraction: 0.,
                    derailed: false,
                };
                car.audio
                    .update(mixer, &bank.clips, &bank.motor, sound_state, STEP);
            }
            service.door_targets = state.target;
        }
    }
}

fn load_bank(
    folder: &Path,
    dat: &openbve_formats::train::TrainDat,
    cache: &mut HashMap<PathBuf, Option<Clip>>,
    report: &mut crate::assets::LoadReport,
) -> Option<Arc<Bank>> {
    let cfg = match read_sound_cfg(folder, None) {
        Ok(cfg) => cfg,
        Err(error) => {
            report
                .warnings
                .push(format!("TFO sound {}: {error}", folder.display()));
            return None;
        }
    };
    let mut decode = |name: &str| -> Option<Clip> {
        let path = match combine_file(folder, name) {
            Ok(resolved) => resolved.0,
            Err(error) => {
                report
                    .warnings
                    .push(format!("TFO sound {} ({name}): {error}", folder.display()));
                return None;
            }
        };
        if !path.is_file() {
            return None;
        }
        let key = path.canonicalize().unwrap_or(path);
        cache
            .entry(key.clone())
            .or_insert_with(|| {
                let bytes = match fs::read(&key) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        report
                            .warnings
                            .push(format!("TFO sound {}: {error}", key.display()));
                        return None;
                    }
                };
                match Clip::decode(bytes) {
                    Ok(clip) => Some(clip),
                    Err(error) => {
                        report
                            .warnings
                            .push(format!("TFO sound {}: {error}", key.display()));
                        None
                    }
                }
            })
            .clone()
    };
    let mut clips = SoundBank::new();
    for group in [SoundGroup::Run, SoundGroup::Motor] {
        let Some(files) = cfg.files.get(&group) else {
            continue;
        };
        for (index, name) in files {
            let Ok(index) = index.parse::<i32>() else {
                continue;
            };
            let Some(clip) = decode(name) else {
                continue;
            };
            let sound = match group {
                SoundGroup::Run => Sound::Run(index),
                SoundGroup::Motor => Sound::Motor(index),
                _ => continue,
            };
            clips.insert(sound, clip);
        }
    }
    if let Some(name) = cfg.file(SoundGroup::Others, "noise")
        && let Some(clip) = decode(name)
    {
        clips.insert(Sound::Noise, clip);
    }
    let mut doors: [[Option<Clip>; 2]; 2] = Default::default();
    for (pair, keys) in doors
        .iter_mut()
        .zip([["openleft", "openright"], ["closeleft", "closeright"]])
    {
        for (slot, key) in pair.iter_mut().zip(keys) {
            if let Some(name) = cfg.file(SoundGroup::Door, key) {
                *slot = decode(name);
            }
        }
    }
    Some(Arc::new(Bank {
        clips,
        doors,
        motor: dat.motor.clone(),
        max_acceleration: dat.maximum_acceleration(),
        deceleration: dat.performance.deceleration,
    }))
}

fn follow_rail(route: &Route, id: RailId, z: f64) -> Option<TrackFollower> {
    let track = if id.0 == 0 {
        &route.track
    } else {
        let tracks = route.secondary.get(&id)?;
        tracks
            .iter()
            .rev()
            .find(|t| t.elements().first().is_some_and(|e| e.start.0 <= z))
            .or_else(|| tracks.first())?
    };
    track.follow(TrackDistance(z), false).ok()
}

impl Soundscape {
    pub fn load_traffic(&mut self, route: &Route) {
        self.traffic.load(&mut self.mixer, route, &mut self.report);
    }

    pub fn traffic_tick(
        &mut self,
        states: &[Option<TrafficState>],
        route: &Route,
        listener: DVec3,
    ) {
        let rail = self
            .rail
            .get_or_insert_with(|| RailSounds::from_route(route));
        self.traffic.tick(
            &mut self.mixer,
            rail,
            states,
            route,
            listener,
            self.interior,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbve_formats::route::{ScriptedService, Side, TravelPoint};
    use openbve_sim::{Controls, Driver, World};

    fn motor_dat() -> &'static str {
        concat!(
            "OPENBVE\n",
            "#ACCELERATION\n",
            "3.6,3.6,50,90,2\n",
            "#PERFORMANCE\n",
            "3.6\n",
            "#BRAKE\n",
            "2\n",
            "#HANDLE\n",
            "0\n1\n8\n",
            "#CAR\n",
            "37\n1\n37\n1\n20\n1\n",
            "#MOTOR_P1\n",
            "1,100,100\n",
            "1,110,100\n",
            "#MOTOR_B1\n",
            "2,120,100\n",
            "2,90,100\n",
        )
    }

    #[test]
    fn tfo_train_plays_motor_run_noise_and_door_audio_then_stops_on_leave() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tfo_dir = dir.path().join("tfo_train");
        let sibling_dir = dir.path().join("shared_sounds");
        fs::create_dir(&tfo_dir)?;
        fs::create_dir(&sibling_dir)?;
        let wav = include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav");
        for name in [
            "Motor1.wav",
            "Motor2.wav",
            "Run0.wav",
            "Loop.wav",
            "DoorOpn.wav",
        ] {
            fs::write(sibling_dir.join(name), wav)?;
        }
        fs::write(tfo_dir.join("Train.dat"), motor_dat())?;
        // Verify sibling ..\ references resolve just like real TFO sound.cfg files.
        fs::write(
            tfo_dir.join("sound.cfg"),
            concat!(
                "Version 1.0\n",
                "[Motor]\n",
                "1 = ..\\shared_sounds\\Motor1.wav\n",
                "2 = ..\\shared_sounds\\Motor2.wav\n",
                "[Run]\n",
                "0 = ..\\shared_sounds\\Run0.wav\n",
                "[Door]\n",
                "Open Left = ..\\shared_sounds\\DoorOpn.wav\n",
                "[Others]\n",
                "Noise = ..\\shared_sounds\\Loop.wav\n",
            ),
        )?;

        let mut route = crate::demo_route()?;
        route.settings.services.push(ScriptedService {
            directory: tfo_dir,
            reversed: false,
            start: 100.,
            lifetime: 60.,
            appearance: [TrackDistance(0.); 2],
            stops: vec![
                TravelPoint {
                    position: TrackDistance(400.),
                    rail: RailId(0),
                    direction: Some(1),
                    doors: Side::Left,
                    dwell: 1.,
                    accelerate: 1.,
                    decelerate: 0.,
                    target: 10.,
                    passing: 0.,
                },
                TravelPoint {
                    position: TrackDistance(600.),
                    rail: RailId(0),
                    direction: Some(1),
                    doors: Side::None,
                    dwell: 5.,
                    accelerate: 0.,
                    decelerate: 1.,
                    target: 0.,
                    passing: 0.,
                },
            ],
        });

        let mut scene = Soundscape::new(None)?;
        scene.load_traffic(&route);
        assert_eq!(scene.traffic.services.len(), 1);

        let train = Train::new(crate::demo_train()?, 400., 0.)?;
        let ear = route.track.follow(TrackDistance(400.), false)?.position.0;
        let sample_at = |t: f64| vec![openbve_sim::traffic::sample(&route.settings.services[0], t)];

        // Before appearance: silent.
        scene.traffic_tick(&sample_at(99.), &route, ear);
        scene.tick(&train, &route, ear)?;
        assert_eq!(scene.mixer.voices(), 0);

        // At appearance: doors open + powered car idle loop plays, no motor yet.
        scene.traffic_tick(&sample_at(100.), &route, ear);
        scene.tick(&train, &route, ear)?;
        assert!(scene.mixer.voices() >= 2);
        assert!(scene.peak > 0.);

        // Accelerating (dwell = 1 + 1 + 1 = 3 s, so t = 104..105 s is accelerating at +1 m/s²):
        // motor RMS becomes non-zero even though player train is stopped with no clips.
        scene.levels = Default::default();
        for step in 0..HZ {
            let t = 104. + f64::from(step) * STEP;
            scene.traffic_tick(&sample_at(t), &route, ear);
            scene.tick(&train, &route, ear)?;
        }
        assert!(
            scene.levels.last_motor_rms > 0.,
            "expected accelerating TFO motor RMS > 0"
        );

        // Cruising at constant speed (rise = 10 s -> ends at 113 s; t = 115..116 s is cruise):
        // motor stops cleanly (motor_rms returns to 0) while run + noise continue.
        let ear_cruise = route.track.follow(TrackDistance(470.), false)?.position.0;
        scene.levels = Default::default();
        for step in 0..HZ {
            let t = 115. + f64::from(step) * STEP;
            scene.traffic_tick(&sample_at(t), &route, ear_cruise);
            scene.tick(&train, &route, ear_cruise)?;
        }
        assert_eq!(
            scene.levels.last_motor_rms, 0.,
            "expected cruising TFO motor RMS == 0"
        );
        assert!(scene.mixer.voices() > 0, "expected run/noise during cruise");

        // Braking (total leg = 10 + 10 + (200 - 100)/10 = 30 s -> fall is 123..133 s):
        // regenerative braking motor table B1 plays.
        let ear_brake = route.track.follow(TrackDistance(570.), false)?.position.0;
        scene.levels = Default::default();
        for step in 0..HZ {
            let t = 125. + f64::from(step) * STEP;
            scene.traffic_tick(&sample_at(t), &route, ear_brake);
            scene.tick(&train, &route, ear_brake)?;
        }
        assert!(
            scene.levels.last_motor_rms > 0.,
            "expected braking TFO motor RMS > 0"
        );

        // After LeaveTime (100 + 60 = 160 s): all TFO voices stop cleanly.
        scene.traffic_tick(&sample_at(161.), &route, ear_brake);
        scene.tick(&train, &route, ear_brake)?;
        assert_eq!(scene.mixer.voices(), 0);

        // Also verify reset_announcements stops active TFO voices immediately.
        scene.traffic_tick(&sample_at(105.), &route, ear);
        assert!(scene.mixer.voices() > 0);
        scene.reset_announcements();
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }

    #[test]
    fn reversed_direction_tfo_uses_power_on_departure_and_brake_on_arrival() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tfo_dir = dir.path().join("rev_tfo");
        fs::create_dir(&tfo_dir)?;
        let wav = include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav");
        // Distinct BVE2 clips: Motor1.wav for P1, Motor2.wav for B1.
        fs::write(tfo_dir.join("Motor1.wav"), wav)?;
        fs::write(tfo_dir.join("Motor2.wav"), wav)?;
        fs::write(tfo_dir.join("Train.dat"), motor_dat())?;

        let mut route = crate::demo_route()?;
        route.settings.services.push(ScriptedService {
            directory: tfo_dir,
            reversed: true,
            start: 10.,
            lifetime: 60.,
            appearance: [TrackDistance(0.); 2],
            stops: vec![
                TravelPoint {
                    position: TrackDistance(600.),
                    rail: RailId(0),
                    direction: Some(-1),
                    doors: Side::None,
                    dwell: 0.,
                    accelerate: 1.,
                    decelerate: 0.,
                    target: 10.,
                    passing: 0.,
                },
                TravelPoint {
                    position: TrackDistance(400.),
                    rail: RailId(0),
                    direction: Some(-1),
                    doors: Side::None,
                    dwell: 5.,
                    accelerate: 0.,
                    decelerate: 1.,
                    target: 0.,
                    passing: 0.,
                },
            ],
        });

        let mut scene = Soundscape::new(None)?;
        scene.load_traffic(&route);
        let train = Train::new(crate::demo_train()?, 500., 0.)?;
        let sample_at = |t: f64| vec![openbve_sim::traffic::sample(&route.settings.services[0], t)];

        // Accelerating in Direction = -1 (t = 12..13 s): positive travel acceleration -> P1.
        let ear_dep = route.track.follow(TrackDistance(590.), false)?.position.0;
        scene.levels = Default::default();
        for step in 0..HZ {
            let t = 12. + f64::from(step) * STEP;
            scene.traffic_tick(&sample_at(t), &route, ear_dep);
            scene.tick(&train, &route, ear_dep)?;
        }
        assert!(scene.levels.last_motor_rms > 0.);

        // Braking in Direction = -1 (fall is t = 30..40 s): negative travel acceleration -> B1.
        let ear_arr = route.track.follow(TrackDistance(420.), false)?.position.0;
        scene.levels = Default::default();
        for step in 0..HZ {
            let t = 35. + f64::from(step) * STEP;
            scene.traffic_tick(&sample_at(t), &route, ear_arr);
            scene.tick(&train, &route, ear_arr)?;
        }
        assert!(scene.levels.last_motor_rms > 0.);
        Ok(())
    }

    #[test]
    fn installed_tmldn_tfo_departure_produces_motor_audio() -> Result<()> {
        let Some(path) = std::env::var_os("OPENBVE_TMLDN_ROUTE") else {
            return Ok(());
        };
        let route = openbve_formats::route::read_route(Path::new(&path), None, 1)?;
        let mut scene = Soundscape::new(None)?;
        scene.set_interior(true);
        scene.mixer.set_voice_limit(32);
        scene.load_traffic(&route);
        assert!(!scene.traffic.services.is_empty());
        let mut world = World::new(&route);
        let id = world.add(
            Train::new(crate::demo_train()?, 999.5, 0.)?,
            Driver::Manual(Controls::default()),
        );
        world.jump(id, 0)?;
        let ear = route.track.follow(TrackDistance(999.5), false)?.position.0;
        let mut peak_motor = 0f64;
        // TMLDN_TFO35_S departs from 999.5 m on rail 10 ~16 s after 07:39:44.
        for _ in 0..35 * HZ {
            world.tick()?;
            let player = world.train(id).context("player")?;
            scene.traffic_tick(world.scripted(), &route, ear);
            scene.tick(player, &route, ear)?;
            peak_motor = peak_motor.max(scene.levels.last_motor_rms);
        }
        eprintln!(
            "TMLDN TFO audio: {}/{} services, {} warnings, peak_motor_rms={peak_motor:.5}",
            scene.traffic.services.len(),
            route.settings.services.len(),
            scene.report.warnings.len(),
        );
        assert!(
            peak_motor > 0.,
            "expected audible TFO motor RMS near Tuen Mun departure"
        );
        Ok(())
    }
}
