//! Host values for animated texture functions and the legacy night blend.
//! OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs, LibRender2/
//! Lighting/Lighting.cs and OpenBveApi/Train/CarBrightness.cs.
use super::*;
use crate::scene::Viewpoint;
use openbve_formats::{
    route::{Event, Lighting},
    script::{ScriptHost, Variable},
};
use openbve_sim::Train;

#[cfg(test)]
mod door_tests;

#[derive(Default, Clone, Copy)]
pub struct Inputs<'a> {
    pub(super) detached: bool,
    pub(super) reversed_body: bool,
    pub(super) services: &'a [Option<openbve_sim::traffic::TrafficState>],
    pub(super) signals: &'a [openbve_sim::Signal],
    pub(super) initial_aspect: i32,
    pub(super) aspect: i32,
    pub(super) section_limit: f64,
    pub(crate) snapshot: bool,
    pub(super) train: Option<&'a Train>,
    pub(super) panel: Option<&'a [i32]>,
    pub(super) controls: openbve_sim::Controls,
    pub(super) power_limit: u32,
    pub(super) brake_limit: u32,
    pub(super) hold: bool,
    pub light: Lighting,
    pub(super) position: f64,
    pub(super) time: f64,
    pub(super) night: f32,
    pub(super) timetable: bool,
    pub(super) table_paths: [Option<&'a Path>; 2],
    pub embedded_table: bool,
    pub(super) wiper_speed: u8,
    pub(super) glass: Option<&'a openbve_formats::cab::Glass>,
    pub wiper_position_fallback: Option<f32>,
    pub weather: [i32; 2],
    pub track_darkness: f32,
    pub(super) overrides: [Option<ImageId>; 2],
    pub(super) cab: f64,
    pub(super) distance: f64,
    pub(super) camera: DVec3,
    pub(super) speed: f64,
    pub(super) acceleration: f64,
    pub(super) cars: usize,
    pub(super) destination: i32,
    pub(super) length: f64,
    pub(super) doors: [f64; 2],
    pub(super) traffic_target: [bool; 2],
}

impl ScriptHost for Inputs<'_> {
    fn query(&mut self, var: Variable, index: Option<i32>) -> f64 {
        use Variable::*;
        // Plugin panel indices are independent of the car count
        // (FunctionScripts.cs:1230-1240).
        if matches!(var, SafetyPluginState) {
            return index
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| self.panel?.get(i))
                .map_or(0., |&v| f64::from(v));
        }
        // FunctionScripts.cs:1486-1526 indexes drops, not cars.
        if matches!(var, RainDrop | SnowFlake) {
            let visible = index
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|n| self.glass?.slots().get(n))
                .and_then(|s| s.visible);
            return f64::from(visible.is_some_and(|v| {
                matches!(var, SnowFlake) == (v == openbve_formats::cab::Precipitation::Snow)
            }));
        }
        if index.is_some_and(|n| n < -(self.cars as i32) || n >= self.cars as i32) {
            return 0.;
        }
        // FunctionScripts.cs:1122-1228 uses the driver's car for panel
        // queries and permits negative indices relative to the rear car.
        let car = self.train.and_then(|t| {
            let n = index.map_or(t.specification().cab.car.0, |i| {
                if i < 0 {
                    (self.cars as i32 + i) as usize
                } else {
                    i as usize
                }
            });
            t.cars().get(n).map(|c| (t, n, c))
        });
        let pressure = || car.map(|(_, _, c)| c.brake.pressures()).unwrap_or_default();
        match var {
            DSD => f64::from(self.train.is_some_and(|train| {
                train.supervision_state() == openbve_sim::SupervisionState::Triggered
            })),
            CylinderCocksStateOfCar => f64::from(car.is_some_and(|(train, index, _)| {
                train.cylinder_cocks_open(openbve_formats::train::CarIndex(index))
            })),
            SectionAspectNumber => f64::from(self.aspect),
            SectionLimit => self.section_limit,
            BrakeMainReservoir | BrakeMainReservoirOfCar => pressure().main,
            BrakeEqualizingReservoir | BrakeEqualizingReservoirOfCar => pressure().equalizing,
            BrakeBrakePipe | BrakeBrakePipeOfCar => pressure().pipe,
            BrakeBrakeCylinder | BrakeBrakeCylinderOfCar => pressure().cylinder,
            BrakeStraightAirPipe | BrakeStraightAirPipeOfCar => pressure().straight,
            ReverserNotch => match self.controls.direction {
                openbve_sim::Direction::Forward => 1.,
                openbve_sim::Direction::Neutral => 0.,
                openbve_sim::Direction::Reverse => -1.,
            },
            EmergencyBrake => f64::from(self.controls.emergency),
            HasHoldBrake => f64::from(self.hold),
            HoldBrake => f64::from(self.controls.hold),
            SafetyPluginAvailable => f64::from(self.panel.is_some()),
            // FunctionScripts.cs:936-1018
            PowerNotch => f64::from(self.controls.power),
            PowerNotches => f64::from(self.power_limit),
            // FunctionScripts.cs 950-963 exposes driver demand and the
            // declared maximum (three air positions, last index two).
            LocoBrakeNotch => self.train.map_or(0., |t| f64::from(t.loco_brake())),
            LocoBrakeNotches => self
                .train
                .map_or(0., |t| f64::from(t.specification().handles.loco_brake)),
            BrakeNotch => f64::from(self.controls.brake),
            BrakeNotches => f64::from(self.brake_limit),
            BrakeNotchLinear if !self.controls.emergency => {
                f64::from(self.controls.brake)
                    + f64::from(self.hold && (self.controls.brake > 0 || self.controls.hold))
            }
            BrakeNotchLinear | BrakeNotchesLinear => {
                f64::from(self.brake_limit) + 1. + f64::from(self.hold)
            }
            TimeSecondsSinceMidnight => self.time,
            TimeHourDigit => (self.time / 3600.).floor(),
            TimeMinuteDigit => (self.time / 60. % 60.).floor(),
            TimeSecondDigit => (self.time % 60.).floor(),
            // FunctionScripts.cs:308-346. The speedometer follows the car's
            // perceived speed, including its lag and wheel slip.
            TrainSpeed | TrainSpeedOfCar => car
                .and_then(|(t, n, _)| t.render(openbve_formats::train::CarIndex(n), 1.))
                .map_or(self.speed, |s| s.speed),
            TrainSpeedometer | TrainSpeedometerOfCar => {
                car.map_or(self.speed, |(_, _, c)| c.perceived_speed)
            }
            TrainAcceleration | TrainAccelerationOfCar => self.acceleration,
            TrainTrackDistance | PlayerTrackDistance => self.distance,
            TrainCars => self.cars as f64,
            TrainDestination => f64::from(self.destination),
            TrainLength => self.length,
            CameraDistance => self.camera.length(),
            CameraXDistance => self.camera.x,
            CameraYDistance => self.camera.y,
            CameraZDistance => self.camera.z,
            Doors | DoorsIndex => self.doors[0].max(self.doors[1]),
            LeftDoors | LeftDoorsIndex => self.doors[0],
            RightDoors | RightDoorsIndex => self.doors[1],
            // FunctionScripts.cs:794-850 reads the commanded end state
            // separately from the current door animation fraction.
            LeftDoorsTarget | LeftDoorsTargetIndex => {
                f64::from(self.train.map_or(self.traffic_target[0], |t| {
                    t.doors.target()[usize::from(self.reversed_body)]
                }))
            }
            RightDoorsTarget | RightDoorsTargetIndex => {
                f64::from(self.train.map_or(self.traffic_target[1], |t| {
                    t.doors.target()[usize::from(!self.reversed_body)]
                }))
            }
            LeftDoorButton => f64::from(self.train.is_some_and(|t| t.doors.buttons[0])),
            RightDoorButton => f64::from(self.train.is_some_and(|t| t.doors.buttons[1])),
            PlayerTrain => f64::from(!self.detached),
            TimetableVisible => f64::from(self.timetable),
            Panel2Timetable => {
                if self.table_paths.iter().any(Option::is_some) {
                    0.
                } else {
                    -1.
                }
            }
            WiperPosition => self.glass.map_or_else(
                || f64::from(self.wiper_position_fallback.unwrap_or(0.0) * 100.0),
                |g| f64::from(g.position()),
            ),
            WiperState => f64::from(self.wiper_speed),
            _ => 0.,
        }
    }
}

impl<'a> Inputs<'a> {
    pub(super) fn new(
        view: &Viewpoint<'a>,
        train: &'a Train,
        r: &Route,
        tables: &HashMap<i32, [Option<ImageId>; 2]>,
    ) -> Self {
        let position = train.position();
        let time = view.world.time();
        let (light, cab) = lighting(r, position, time);
        let driver = train.specification().cab.car;
        let front_axle = train
            .render(driver, view.alpha)
            .zip(train.cars().get(driver.0))
            .map_or(position, |(state, car)| {
                state.position.0 + car.axle_offsets()[1]
            });
        // UpdateCustomTimetable replaces only channels supplied by the station.
        let mut overrides = tables.get(&0).copied().unwrap_or_default();
        for table in r
            .stations
            .iter()
            .take_while(|s| s.position.0 <= position)
            .filter_map(|s| s.timetable.and_then(|i| tables.get(&i)))
        {
            overrides = [table[0].or(overrides[0]), table[1].or(overrides[1])];
        }
        let signals = view.world.signals();
        // SignalSection.UpdateFrontForward skips invisible section entries.
        let passed = r.sections.partition_point(|s| s.position.0 <= position);
        let current = r.sections[..passed].iter().rposition(|s| !s.invisible);
        let next_section = current.map_or(0, |i| i + 1);
        let limit = current
            .and_then(|i| signals.get(i))
            .and_then(|s| r.settings.signal_speeds.get(&s.aspect_for(view.id)))
            .copied()
            .unwrap_or(f64::INFINITY);
        Self {
            detached: false,
            reversed_body: false,
            services: view.world.scripted(),
            signals,
            initial_aspect: view.world.initial_signal_aspect(),
            aspect: signals.get(next_section).map_or(0, |s| s.aspect),
            section_limit: if limit.is_finite() { limit } else { -1. },
            snapshot: false,
            train: Some(train),
            controls: view.controls,
            panel: view.panel,
            power_limit: train.specification().handles.power,
            brake_limit: crate::safety::brake_limit(train.specification()),
            hold: train.specification().devices.hold_brake,
            position,
            time,
            cab,
            light,
            night: darkness(light),
            camera: view.eye.position.0,
            timetable: view.timetable,
            table_paths: [None; 2],
            embedded_table: false,
            glass: None,
            wiper_position_fallback: None,
            wiper_speed: view.wiper_speed,
            track_darkness: 0.,
            weather: weather(r, front_axle, view.ui.legacy_rain),
            overrides,
            speed: train.speed(),
            acceleration: train.acceleration(),
            cars: train.cars().len(),
            destination: view
                .world
                .destination(view.id)
                .unwrap_or(r.settings.destination),
            length: train.length(),
            traffic_target: [false; 2],
            doors: train
                .render(driver, view.alpha)
                .map_or_else(|| train.doors.fraction(), |s| s.doors),
            distance: 0.,
        }
    }
    pub fn detached(&self, train: &'a Train, controls: openbve_sim::Controls) -> Self {
        Self {
            detached: true,
            train: Some(train),
            panel: None,
            controls,
            power_limit: 0,
            brake_limit: 0,
            speed: train.speed(),
            acceleration: train.acceleration(),
            doors: train.doors.fraction(),
            cars: train.cars().len(),
            position: train.position(),
            length: train.length(),
            destination: 0,
            aspect: 0,
            section_limit: -1.,
            ..*self
        }
    }

    pub(crate) fn for_sound(
        train: &'a Train,
        camera: DVec3,
        time: f64,
        panel: Option<&'a [i32]>,
        controls: openbve_sim::Controls,
    ) -> Self {
        Self {
            train: Some(train),
            camera,
            panel,
            controls,
            time,
            speed: train.speed(),
            acceleration: train.acceleration(),
            cars: train.cars().len(),
            position: train.position(),
            length: train.length(),
            doors: train.doors.fraction(),
            ..Default::default()
        }
    }
    pub(crate) fn at(&self, z: f64, pose: Pose) -> Self {
        Self {
            distance: z - z.clamp(self.position - self.length, self.position),
            camera: self.camera - pose.position.0,
            ..*self
        }
    }
    pub fn car(&self, r: &Route, z: f64, pose: Pose) -> Self {
        let mut inputs = self.at(z, pose);
        let mut prev = (0., 1f32);
        for e in &r.events {
            if let Event::Brightness(value) = e.kind {
                if e.position.0 > z {
                    if prev.0 > 0. {
                        let t = ((z - prev.0) / (e.position.0 - prev.0)) as f32;
                        prev.1 = prev.1 * (1. - t) + value * t;
                    }
                    break;
                }
                prev = (e.position.0, value);
            }
        }
        let dnb = (255. * (1. - f64::from(prev.1)))
            .round_ties_even()
            .min(self.cab) as u8;
        inputs.track_darkness = 1. - prev.1.clamp(0., 1.);
        inputs.night = (self.night + f32::from(dnb) / 255.).min(1.);
        inputs
    }
}

// Windscreen.Intensity and Plugin.UpdateBeacon. Keep native Track.Snow
// active when Track.Rain also emits a compatibility beacon.
fn weather(route: &Route, front_axle: f64, legacy_rain: Option<i32>) -> [i32; 2] {
    let [rain, snow] = route
        .track
        .follow(openbve_math::TrackDistance(front_axle), false)
        .map(|s| [s.rain, s.snow])
        .unwrap_or_default();
    if snow > 0 {
        [rain, snow]
    } else {
        [legacy_rain.unwrap_or(rain).clamp(0, 100), 0]
    }
}

pub(super) fn darkness(light: Lighting) -> f32 {
    let sum = |color: Option<[u8; 3]>| {
        color
            .unwrap_or([178; 3])
            .into_iter()
            .map(f32::from)
            .sum::<f32>()
    };
    1. - (sum(light.ambient).max(sum(light.directional)) / 480.).min(1.)
}

#[test]
fn front_axle_weather_beacon_and_script_queries() -> Result<()> {
    use openbve_formats::{
        cab::{Glass, parse_panel2},
        script::Variable,
    };
    let route = openbve_formats::route::parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("weather.csv"),
        "With Track\n0,.Pitch 0\n25,.Rain 40\n50,.Snow 95\n75,.Snow 0,.Rain 0\n100,.Pitch 0",
        1,
    )?;
    assert_eq!(weather(&route, 24.99, None), [0, 0]);
    assert_eq!(weather(&route, 25., None), [40, 0]);
    assert_eq!(weather(&route, 50., Some(40)), [40, 95]);
    assert_eq!(weather(&route, 75., Some(150)), [100, 0]);
    let panel = parse_panel2("[Windscreen]\nNumberOfDrops=8\nDropLife=600");
    let cfg = panel.windscreens.first().context("windscreen config")?;
    let mut glass = Glass::new(cfg, 1, 0);
    for _ in 0..180 {
        glass.update(cfg, 1. / 120., 0, [0, 100]);
    }
    let mut host = Inputs {
        glass: Some(&glass),
        cars: 1,
        wiper_speed: 2,
        ..Default::default()
    };
    assert_eq!(host.query(Variable::WiperPosition, None), 100.);
    assert_eq!(host.query(Variable::WiperState, None), 2.);
    assert_eq!(host.query(Variable::SnowFlake, Some(7)), 1.);
    assert_eq!(host.query(Variable::RainDrop, Some(7)), 0.);
    assert_eq!(host.query(Variable::SnowFlake, Some(8)), 0.);
    Ok(())
}

fn lighting(route: &Route, z: f64, time: f64) -> (Lighting, f64) {
    let base = route
        .events
        .iter()
        .rev()
        .find_map(|event| match event.kind {
            Event::Lighting(l) if event.position.0 <= z => Some(l),
            _ => None,
        })
        .unwrap_or(route.settings.lighting);
    let key = base.dynamic.unwrap_or(i32::MAX);
    let Some(frames) = route
        .settings
        .light_sets
        .get(&key)
        .filter(|frames| !frames.is_empty())
    else {
        return (base, 255.);
    };
    let time = time.rem_euclid(86400.);
    let k = frames.partition_point(|f| f.time <= time) % frames.len();
    let a = frames[(k + frames.len() - 1) % frames.len()];
    let b = frames[k];
    let span = (b.time - a.time).rem_euclid(86400.);
    if span == 0. {
        return (a.lighting, a.cab);
    }
    let mu = (time - a.time).rem_euclid(86400.) / span;
    let t = (1. - (mu * std::f64::consts::PI).cos()) * 0.5;
    let mix = |a: Option<[u8; 3]>, b: Option<[u8; 3]>| {
        let a = a.unwrap_or([178; 3]);
        let b = b.unwrap_or([178; 3]);
        Some(std::array::from_fn(|i| {
            (f64::from(a[i]) * (1. - t) + f64::from(b[i]) * t) as u8
        }))
    };
    (
        Lighting {
            ambient: mix(a.lighting.ambient, b.lighting.ambient),
            directional: mix(a.lighting.directional, b.lighting.directional),
            ..base
        },
        a.cab * (1. - t) + b.cab * t,
    )
}

#[test]
fn animated_door_target_changes_before_the_leaf_reaches_its_stop() -> Result<()> {
    use openbve_formats::{
        route::Side,
        script::{FunctionScriptProgram, ScriptState},
    };
    let mut t = Train::new(crate::demo_train()?, 0., 0.)?;
    let expression =
        FunctionScriptProgram::infix("If[leftdoorstarget == 1, leftdoors, 1 - leftdoors]")?;
    for (opening, expected) in [(true, 0.25), (false, 0.75)] {
        t.doors.buttons = [!opening, opening];
        if opening {
            t.open_doors(Side::Left);
        } else {
            t.doors.close(Side::Left);
        }
        let mut host = Inputs {
            train: Some(&t),
            cars: t.cars().len(),
            doors: [0.25, 0.],
            ..Default::default()
        };
        assert_eq!(
            host.query(Variable::LeftDoorsTargetIndex, Some(-1)),
            f64::from(opening)
        );
        assert_eq!(host.query(Variable::RightDoorsTarget, None), 0.);
        let mut reversed = Inputs {
            reversed_body: true,
            doors: [0., 0.25],
            ..host
        };
        assert_eq!(
            reversed.query(Variable::RightDoorsTarget, None),
            f64::from(opening)
        );
        assert_eq!(reversed.query(Variable::LeftDoorsTarget, None), 0.);
        assert_eq!(reversed.query(Variable::RightDoors, None), 0.25);
        assert_eq!(
            host.query(Variable::LeftDoorButton, None),
            f64::from(!opening)
        );
        assert_eq!(
            host.query(Variable::RightDoorButton, None),
            f64::from(opening)
        );
        assert_eq!(
            expression.evaluate(&mut host, &mut ScriptState::default(), 0.),
            expected
        );
    }
    Ok(())
}

#[test]
fn steam_metadata_and_supervision_drive_live_animation_queries() -> Result<()> {
    use openbve_formats::{
        script::{FunctionScriptProgram, ScriptState},
        train::{Intervention, ResetMode, SteamEquipment, SupervisionConfig, SupervisionTrigger},
    };
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("Steam Unit.eng");
    std::fs::write(
        &path,
        "SIMISA@@@@@@@@@@JINX0D0t______\r\nWagon(Unit) Engine(Unit Type(Steam))",
    )?;
    let mut t = Train::new(crate::demo_train()?, 0., 0.)?;
    t.fit_cylinder_cocks(SteamEquipment::read(&path)?.automatic);
    t.configure_supervision(SupervisionConfig {
        intervention: Intervention::CutsPower,
        reset: ResetMode::Independent,
        trigger: SupervisionTrigger::Always,
        alert_time: 0.,
        intervention_time: 0.,
        required_stop: 0.,
        loop_alert: false,
        loop_alarm: false,
    });
    let expression = FunctionScriptProgram::infix("CylinderCocksState[0] + 2 * dsd")?;
    let value = |t: &Train| {
        let mut host = Inputs {
            train: Some(t),
            cars: t.cars().len(),
            ..Default::default()
        };
        expression.evaluate(&mut host, &mut ScriptState::default(), 0.)
    };
    assert_eq!(value(&t), 0.);
    t.toggle_cylinder_cocks();
    assert_eq!(value(&t), 1.);
    t.step(Default::default(), Default::default());
    assert_eq!(value(&t), 3.);
    t.driver_supervision(true);
    assert_eq!(value(&t), 1.);
    t.toggle_cylinder_cocks();
    assert_eq!(value(&t), 0.);
    Ok(())
}

#[test]
fn cab_digits_follow_driver_and_rear_car_instead_of_consist_average() -> Result<()> {
    let t = Train::new(crate::demo_train()?, 0., 5.2)?;
    let mut host = Inputs {
        train: Some(&t),
        cars: t.cars().len(),
        speed: 0.,
        ..Default::default()
    };
    for (var, index) in [
        (Variable::TrainSpeedometer, None),
        (Variable::TrainSpeed, None),
        (Variable::TrainSpeedometerOfCar, Some(-1)),
        (Variable::TrainSpeedOfCar, Some(0)),
    ] {
        assert_eq!((host.query(var, index).abs() * 3.6).floor(), 18.);
    }
    assert_eq!(
        host.query(Variable::TrainSpeedometerOfCar, Some(t.cars().len() as i32)),
        0.
    );
    Ok(())
}
