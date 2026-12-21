pub(crate) mod camera;
mod hmi;
mod terminal;
mod trial;
use crate::{
    desktop::{Output, View},
    safety::{Safety, brake_limit},
    scene::{Display, Viewpoint},
    sound::Soundscape,
};
use anyhow::{Context, Result};
use openbve_formats::route::{Route, Side};
use openbve_plugin_host::Event;
use openbve_sim::{Controls, Direction, Driver, HZ, StationState, Train, TrainId, World};

use openbve_formats::train::{BrakeSystem, HandleType};

// CabHandles.cs dispatches absolute options through the individual driver
// handles. Twin levers can coexist. The two interlocks have different roles.
struct DriverHandles {
    kind: HandleType,
    air: bool,
    power: u32,
    brake: u32,
    reverse: bool,
}
impl DriverHandles {
    fn power(&self, c: &mut Controls, option: i32) {
        if self.kind == HandleType::Single {
            c.emergency = false;
            c.brake = 0;
        }
        c.power = if self.kind != HandleType::Twin && c.brake != 0 {
            0
        } else {
            (option.max(0) as u32).min(self.power)
        };
    }
    fn brake(&self, c: &mut Controls, option: i32) {
        c.emergency = false;
        c.hold = false;
        c.brake = (option.max(0) as u32).min(if self.air { 2 } else { self.brake });
        if !self.air
            && self.kind != HandleType::Twin
            && (self.kind == HandleType::Single || c.brake != 0)
        {
            c.power = 0;
        }
    }
    fn reverser(&self, c: &mut Controls, option: i32) {
        if self.kind == HandleType::InterlockedReverser && c.power != 0 {
            return;
        }
        let value = option.signum();
        c.direction = match if self.reverse { -value } else { value } {
            -1 => Direction::Reverse,
            1 => Direction::Forward,
            _ => Direction::Neutral,
        };
    }
}

// TrainManager/Handles/CabHandles.cs. Cross neutral one notch at a time.
// The driver handle is independent of any restriction applied by ATS.
pub(crate) fn step_single(
    c: &mut Controls,
    action: Action,
    power: u32,
    brake: u32,
    has_hold: bool,
) {
    use Action::*;
    match action {
        BrakeUp | Neutral if c.power > 0 => c.power -= 1,
        PowerUp | Neutral | BrakeDown if c.emergency => c.emergency = false,
        PowerUp | Neutral | BrakeDown if c.brake > 0 => {
            c.brake -= 1;
            c.hold = has_hold && c.brake == 0;
        }
        PowerUp | Neutral | BrakeDown if c.hold => c.hold = false,
        PowerUp => c.power = c.power.saturating_add(1).min(power),
        BrakeUp if has_hold && c.brake == 0 && !c.hold && !c.emergency => c.hold = true,
        BrakeUp if !c.emergency => {
            c.hold = false;
            c.brake = c.brake.saturating_add(1).min(brake);
        }
        HoldBrake if has_hold && !c.emergency && c.brake <= 1 => {
            c.power = 0;
            c.brake = 0;
            c.hold = true;
        }
        Emergency => {
            c.hold = false;
            c.power = 0;
            c.brake = brake;
            c.emergency = true;
        }
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    Cab,
    Exterior,
    Track,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Camera(Camera),
    CabNoPanel,
    PowerUp,
    PowerNotch(i32),
    BrakeNotch(i32),
    ReverserPosition(i32),
    PowerAxis(i16),
    BrakeAxis(i16),
    SingleAxis(i16),
    ReverserAxis(i8),
    PowerDown,
    BrakeUp,
    BrakeDown,
    HoldBrake,
    CylinderCocks,
    DriverSupervision(bool),
    HandleReleased { power: bool },
    PlayMicSounds,
    Uncouple(openbve_sim::CouplerEnd),
    LocoBrake(i32),
    Emergency,
    Forward,
    Backward,
    LeftDoors,
    RightDoors,
    Horn,
    OtherHorn(openbve_plugin_host::Horn),
    ReleaseHorn(openbve_plugin_host::Horn),
    Wiper(i8),
    Scroll(i32),
    Move([i8; 3]),
    Roll(i8),
    PreviousPoint,
    ResetCamera,
    HeadOut(i8),
    CameraRestriction,
    ReadSpeed,
    ReadSignal,
    ContactSignaller,
    ReadStation,
    ReadLimit,
    ShowEvents,
    Key(i32, bool),
    ToggleAi,
    ToggleTimetable,
    Neutral,
    Pan(i32, i32),
    Zoom(i32),
    Car(i32),
    FlyBy,
    PointOfInterest,
    ToggleMute,
    ToggleConstantSpeed,
    HeadlightToggle,
    HeadlightBeam,
}

pub struct Engine<'a> {
    pub debug: terminal::Session,
    preferences: crate::Config,
    route: &'a Route,
    world: World<'a>,
    id: TrainId,
    controls: Controls,
    actual: Controls,
    automatic: bool,
    timetable: bool,
    cab_offset: f64,
    cab_sway: bool,
    wiper_speed: u8,
    idle_seconds: f64,
    time_factor: f64,
    axis_emergency: bool,
    timetable_mode: String,
    rig: camera::Rig,
    trace_cab_motion: bool,
    restricted: bool,
    ease_interior: bool,
    ease_exterior: bool,
    transition_seconds: f64,
    pub ui: crate::overlay::State,
    camera: Camera,
    car: usize,
    fly_by: bool,
    fly_zoom: bool,
    lookahead: bool,
    anchor: f64,
    remainder: f64,
    plugin: Option<Safety>,
    fault: Option<String>,
    audio: Soundscape,
    display: Box<dyn Display + 'a>,
    extent: [u32; 2],
    label: String,
    max_speed: f64,
    beacons: u64,
    trial: Option<trial::Run>,
    pub profile_log: Option<std::path::PathBuf>,
    pub benchmark: Option<(f64, f64, [u32; 2])>,
    pub timings: openbve_rhi::profile::Sample,
}

impl Drop for Engine<'_> {
    fn drop(&mut self) {
        if let Some(plugin) = self.plugin.take()
            && let Err(error) = plugin.unload()
        {
            eprintln!("Plugin shutdown failed: {error}");
        }
    }
}

// TrainDatParser sets the driver's service notch, including automatic air.
fn initial_controls(change: Option<i32>, limit: u32, air: bool) -> Controls {
    let emergency = matches!(change, Some(0 | 1));
    let service = change == Some(-1) && !air;
    Controls {
        emergency,
        brake: if service {
            (0.7 * f64::from(limit)).round_ties_even() as u32
        } else {
            limit
        },
        direction: if emergency {
            Direction::Neutral
        } else {
            Direction::Forward
        },
        ..Controls::default()
    }
}

#[test]
fn route_change_startup_handles() {
    assert_eq!(initial_controls(Some(-1), 8, false).brake, 6);
    assert_eq!(initial_controls(Some(-1), 2, true).brake, 2);
    for change in [0, 1] {
        let c = initial_controls(Some(change), 8, false);
        assert!(c.emergency && c.direction == Direction::Neutral);
    }
}

impl<'a> Engine<'a> {
    pub fn initial_view(&mut self) {
        match self
            .route
            .settings
            .viewpoint
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "1" | "exterior" => self.camera = Camera::Exterior,
            "2" | "track" => self.camera = Camera::Track,
            name @ ("3" | "4" | "flyby" | "flybyzooming") => {
                self.camera = Camera::Track;
                self.fly_by = true;
                self.fly_zoom = matches!(name, "4" | "flybyzooming");
            }
            _ => {}
        }
    }
    pub fn new(
        route: &'a Route,
        mut train: Train,
        plugin: Option<Safety>,
        mut audio: Soundscape,
        display: Box<dyn Display + 'a>,
        extent: [u32; 2],
        label: String,
    ) -> Self {
        let mut world = World::new(route);
        let dat = train.specification();
        let driver_car = dat.cab.car.0;
        let limit = brake_limit(dat);
        let controls = initial_controls(
            route.settings.change,
            limit,
            dat.brake.system == BrakeSystem::AutomaticAir,
        );
        let settings = crate::ui::options().unwrap_or_default();
        let enabled = |key| {
            !settings
                .get("simulation", key)
                .is_some_and(|s| s.eq_ignore_ascii_case("false"))
        };
        world.collisions = enabled("collisions");
        train.configure_roll(enabled("toppling"), enabled("derailments"));
        train.configure_loading_sway(
            settings
                .get("simulation", "loadingsway")
                .is_some_and(|s| s.eq_ignore_ascii_case("true")),
        );
        audio.apply_preferences(&settings);
        audio.configure_doors(&mut train);
        let anchor = camera::track_anchor(&train);
        let id = world.add(train, Driver::Manual(controls));
        Self {
            debug: Default::default(),
            preferences: settings.clone(),
            idle_seconds: 0.,
            time_factor: settings
                .get("simulation", "acceleratedtimefactor")
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|v| *v > 0)
                .unwrap_or(5)
                .min(100) as f64,
            axis_emergency: !settings
                .get("controls", "joystickAxisEB")
                .is_some_and(|s| s.eq_ignore_ascii_case("false")),
            timetable_mode: settings
                .get("interface", "timetablemode")
                .unwrap_or("Default")
                .to_ascii_lowercase(),
            route,
            world,
            id,
            controls,
            actual: controls,
            automatic: false,
            timetable: false,
            cab_offset: 0.,
            cab_sway: enabled("cabSway"),
            wiper_speed: 0,
            rig: Default::default(),
            trace_cab_motion: std::env::var("OPENBVE_CAB_MOTION").is_ok_and(|s| s == "1"),
            restricted: true,
            ease_interior: settings.get("display", "cameraInteriorTransition") != Some("false"),
            ease_exterior: settings.get("display", "cameraExteriorTransition") != Some("false"),
            transition_seconds: settings
                .get("display", "cameraTransitionSpeed")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.)
                .unwrap_or(0.4),
            ui: crate::overlay::State::from_settings(&settings),
            car: driver_car,
            fly_by: false,
            fly_zoom: false,
            lookahead: false,
            camera: Camera::Cab,
            anchor,
            remainder: 0.,
            plugin,
            fault: None,
            audio,
            display,
            extent,
            label,
            max_speed: 0.,
            beacons: 0,
            trial: None,
            benchmark: None,
            profile_log: None,
            timings: Default::default(),
        }
    }
    fn train(&self) -> Result<&Train> {
        self.world.train(self.id).context("missing player train")
    }
    pub fn begin_profile(&self) -> Result<()> {
        let frame = self.timings.frame + 1;
        openbve_rhi::profile::begin(frame, self.display.profile_frame(frame)?);
        Ok(())
    }
    pub fn frame_stats(&self) -> Result<(f64, f64, bool, u32)> {
        let train = self.train()?;
        Ok((
            train.position(),
            train.speed() * 3.6,
            self.ui.waiting_for_scenery,
            self.display.vendor_presents(),
        ))
    }
    pub fn toggle_fast(&mut self) {
        let inhibited = self
            .plugin
            .as_ref()
            .is_some_and(|p| p.disable_time_acceleration);
        self.ui.toggle_fast(self.time_factor, inhibited);
        crate::debug::log(
            crate::debug::Level::Debug,
            "sim",
            format!(
                "time acceleration fast={} factor={}x inhibited={inhibited} expert={}",
                self.ui.fast, self.time_factor, self.ui.expert
            ),
        );
    }
    pub fn toggle_switch_map(&mut self) -> Result<()> {
        if self.ui.switch_map.take().is_none() {
            let t = self.train()?;
            let front = t
                .render(openbve_formats::train::CarIndex(0), 1.)
                .context("missing front axle")?
                .position
                .0
                + t.cars()[0].axle_offsets()[1];
            let center = if self.camera == Camera::Track {
                self.anchor
            } else {
                front
            };
            self.ui.switch_map = Some(crate::overlay::switches::Dialog::new(
                self.route,
                &self.world,
                front,
                center,
            ));
        }
        Ok(())
    }
    pub fn switch_click(&mut self, size: [i32; 2], wheel: Option<bool>) {
        use crate::overlay::switches::Hit;
        if let Some(map) = self.ui.switch_map.as_mut()
            && let Some(hit) = wheel.map(Hit::Zoom).or_else(|| map.hit(&self.world, size))
            && map.activate(self.route, &mut self.world, hit)
        {
            self.ui.switch_map = None;
        }
    }
    pub fn input(&mut self, action: Action) -> Result<()> {
        use Action::*;
        self.idle_seconds = 0.;
        let action = self.ui.resolve_panel(action);
        let dat = self.train()?.specification();
        let single = self.is_single();
        let has_hold = dat.devices.hold_brake;
        let (power, brake) = (
            dat.handles.driver_power.min(dat.handles.power),
            brake_limit(dat).min(dat.handles.driver_brake),
        );
        let handles = DriverHandles {
            kind: dat.handles.kind,
            air: dat.brake.system == BrakeSystem::AutomaticAir,
            power,
            brake,
            reverse: self.route.track.direction == openbve_math::TrackDirection::Reverse,
        };
        if !single && matches!(action, PowerUp | PowerDown | BrakeUp | BrakeDown) {
            self.world
                .train_mut(self.id)
                .context("missing train")?
                .supervision_handle(matches!(action, PowerUp | PowerDown));
        }
        let c = &mut self.controls;
        match action {
            PowerAxis(_) | BrakeAxis(_) | SingleAxis(_) | ReverserAxis(_) if self.automatic => {}
            ReverserAxis(v) => handles.reverser(c, i32::from(v)),
            PowerAxis(v) => {
                c.power = (f64::from(v) * f64::from(power) / 32767.).round_ties_even() as u32
            }
            BrakeAxis(v) | SingleAxis(v) => {
                let signed = f64::from(v) / 32767.;
                let combined = matches!(action, SingleAxis(_));
                let b = if combined { -signed } else { signed };
                let notch =
                    (b * (f64::from(brake) + 1. + f64::from(has_hold))).round_ties_even() as u32;
                let requested = notch.saturating_sub(u32::from(has_hold));
                if requested <= brake || self.axis_emergency || (!combined && has_hold) {
                    c.hold = has_hold && notch == 1;
                    c.emergency = requested > brake;
                    c.brake = requested.min(brake);
                    if combined {
                        c.power = (signed * f64::from(power)).round_ties_even() as u32;
                    }
                }
            }
            ReadSpeed | ReadSignal | ReadStation | ReadLimit | ContactSignaller => {
                let train = self.train()?;
                let front = train.position();
                let rear = front - train.length();
                let speed = train.speed();
                let now = self.ui.elapsed;
                let readout = &mut self.ui.readout;
                match action {
                    ReadSpeed => readout.speed(self.route, speed, now),
                    ReadSignal => readout.signal(self.route, &self.world, front, now, true),
                    ReadStation => readout.station(self.route, front, now, true),
                    ReadLimit => readout.limits(self.route, front, rear, now),
                    _ => readout.signaller(self.route, &mut self.world, front, now),
                }
            }
            ShowEvents => self.ui.show_events ^= true,
            CameraRestriction => self.restricted ^= true,
            HeadOut(_) | Camera(_) | ResetCamera | Zoom(_) | Car(_) | FlyBy | PointOfInterest
            | PreviousPoint => self.camera_action(action)?,
            Wiper(delta) => {
                self.wiper_speed = self.wiper_speed.saturating_add_signed(delta).min(2);
                if let Some(plugin) = &mut self.plugin {
                    plugin
                        .events
                        .push(Event::KeyDown(if delta > 0 { 20 } else { 21 }));
                }
            }
            Scroll(delta) => self.ui.scroll = self.ui.scroll.saturating_add(delta).max(0),
            ToggleTimetable => {
                if self.timetable_mode == "none" {
                    return Ok(());
                }
                let settings = &self.route.settings;
                if self.timetable && !self.ui.paper && self.timetable_mode != "prefercustom" {
                    self.ui.paper = true;
                } else {
                    self.timetable = !self.timetable;
                    self.ui.paper = self.timetable_mode == "autogenerated"
                        || (settings.timetable_day.is_empty()
                            && settings.timetable_night.is_empty());
                }
                self.ui.scroll = 0;
            }
            ToggleMute => self.audio.toggle_mute(),
            PlayMicSounds => self.audio.toggle_mic(),
            HandleReleased { power } => self
                .world
                .train_mut(self.id)
                .context("missing train")?
                .supervision_handle(power),
            CylinderCocks => self
                .world
                .train_mut(self.id)
                .context("missing train")?
                .toggle_cylinder_cocks(),
            DriverSupervision(down) => self
                .world
                .train_mut(self.id)
                .context("missing train")?
                .driver_supervision(down),
            Uncouple(end) => {
                let selected = self.car;
                let result = (self.camera == crate::Camera::Exterior).then(|| {
                    if !self.automatic {
                        self.world
                            .set_driver(self.id, Driver::Manual(self.controls));
                    }
                    self.world
                        .uncouple(self.id, openbve_formats::train::CarIndex(selected), end)
                });
                if let Some(Ok(car)) = result {
                    self.car = car.0;
                    self.audio.uncouple(end);
                    if let Some(Driver::Manual(controls)) = self.world.driver(self.id) {
                        self.controls = controls;
                    }
                }
                self.ui
                    .uncouple_notice(selected, end, result.map(|r| r.map(|_| ())));
            }
            ToggleConstantSpeed => {
                let train = self
                    .world
                    .train_mut(self.id)
                    .context("missing player train")?;
                train.set_constant_speed(!train.constant_speed());
            }
            HeadlightToggle => {
                let settings = &mut self.display.inspector().settings;
                settings.headlight_on = !settings.headlight_on;
                let msg = if !settings.headlight_on {
                    "Headlights: Off"
                } else if settings.headlight_high_beam {
                    "Headlights: High Beam"
                } else {
                    "Headlights: Low Beam"
                };
                self.ui.notice = Some((self.ui.elapsed + 3.0, msg.into()));
            }
            HeadlightBeam => {
                let settings = &mut self.display.inspector().settings;
                if !settings.headlight_on {
                    settings.headlight_on = true;
                    settings.headlight_high_beam = false;
                } else {
                    settings.headlight_high_beam = !settings.headlight_high_beam;
                }
                let msg = if settings.headlight_high_beam {
                    "Headlights: High Beam"
                } else {
                    "Headlights: Low Beam"
                };
                self.ui.notice = Some((self.ui.elapsed + 3.0, msg.into()));
            }
            LocoBrake(delta) => {
                let train = self.world.train_mut(self.id).context("missing train")?;
                let next = train
                    .loco_brake()
                    .saturating_add_signed(delta)
                    .min(train.loco_brake_limit());
                train.set_loco_brake(next);
            }

            ToggleAi if self.ui.restricted_in_expert() => {}
            ToggleAi => {
                self.automatic = !self.automatic;
                if !self.automatic {
                    self.controls = self.actual;
                }
            }
            LeftDoors | RightDoors => {
                if let Some(plugin) = &mut self.plugin {
                    plugin
                        .events
                        .push(Event::KeyDown(if action == LeftDoors { 35 } else { 36 }));
                }
                let t = self.world.train_mut(self.id).context("missing train")?;
                let (side, index) = if action == LeftDoors {
                    (Side::Left, 0)
                } else {
                    (Side::Right, 1)
                };
                // ProcessControls.Digital.cs:594-640. A partly open leaf is
                // Mixed and remains eligible for a reopen command.
                use openbve_formats::train::DoorMode;
                let devices = t.specification().devices;
                if !t.doors.buttons[index] {
                    if t.doors.fraction()[index] == 1. {
                        if devices.close != DoorMode::Automatic {
                            t.doors.close(side);
                        }
                    } else if devices.open != DoorMode::Automatic {
                        t.open_doors(side);
                    }
                    t.doors.buttons[index] = true;
                }
            }
            Key(code, pressed) => {
                if (35..=36).contains(&code) {
                    let train = self.world.train_mut(self.id).context("missing train")?;
                    train.doors.buttons[(code - 35) as usize] = pressed;
                }
                if let Some(plugin) = &mut self.plugin {
                    plugin.events.push(if pressed {
                        Event::KeyDown(code)
                    } else {
                        Event::KeyUp(code)
                    });
                }
            }
            Horn | OtherHorn(_) => {
                let which = if let OtherHorn(which) = action {
                    which
                } else {
                    openbve_plugin_host::Horn::Primary
                };
                self.audio.horn(which, true);
                if let Some(plugin) = &mut self.plugin {
                    plugin.events.push(Event::HornBlow(which));
                }
            }
            ReleaseHorn(which) => self.audio.horn(which, false),
            _ => {
                if self.automatic {
                    *c = self.actual;
                    self.automatic = false;
                }
                match action {
                    PowerUp | BrakeUp | BrakeDown | Neutral | HoldBrake if single => {
                        step_single(c, action, power, brake, has_hold)
                    }
                    PowerUp if !c.emergency && c.brake == 0 => {
                        c.power = c.power.saturating_add(1).min(power)
                    }
                    PowerDown => c.power = c.power.saturating_sub(1),
                    BrakeUp | BrakeDown | Emergency | HoldBrake => {
                        if action == BrakeUp {
                            c.power = 0;
                        }
                        let prior = c.power;
                        step_single(c, action, power, brake, has_hold);
                        if action == HoldBrake {
                            c.power = prior;
                        }
                    }
                    PowerNotch(n) => handles.power(c, n),
                    BrakeNotch(n) => handles.brake(c, n),
                    ReverserPosition(n) => handles.reverser(c, n),
                    Forward | Backward => {
                        let current = match c.direction {
                            Direction::Reverse => -1,
                            Direction::Neutral => 0,
                            Direction::Forward => 1,
                        };
                        handles.reverser(c, current + if action == Forward { 1 } else { -1 });
                    }
                    _ => {}
                }
            }
        }
        match action {
            Camera(_) | Car(_) | FlyBy | PointOfInterest | PreviousPoint | HeadOut(_) => {
                self.ui.camera_notice(
                    self.camera,
                    self.car,
                    self.lookahead,
                    self.fly_by,
                    self.fly_zoom,
                );
            }
            CameraRestriction => self.ui.restriction(self.restricted),
            _ => {}
        }
        Ok(())
    }
    fn tick(&mut self) -> Result<()> {
        if let Some((_, speed, _)) = self.benchmark {
            self.world
                .train_mut(self.id)
                .context("benchmark train")?
                .set_benchmark_velocity(speed)?;
        }
        if let Some(mut run) = self.trial.take() {
            run.drive(self)?;
            self.trial = Some(run);
        }
        self.world.set_driver(
            self.id,
            if self.automatic {
                Driver::Automatic
            } else {
                Driver::Manual(self.controls)
            },
        );
        let time = self.world.time();
        if let Some(plugin) = &mut self.plugin {
            plugin.observe(self.world.preceding(self.id));
        }
        self.world.tick_with(|id, t, signals, requested| {
            if id != self.id {
                return requested;
            }
            if self.automatic {
                self.controls = requested;
            }
            let mut effective = requested;
            if let Some(plugin) = &mut self.plugin {
                match plugin.update(self.route, id, t, signals, requested, time) {
                    Ok(handles) => {
                        effective = handles;
                        self.audio.plugin(&plugin.sound);
                    }
                    Err(error) => {
                        eprintln!("ATS failed: {error}");
                        self.fault = Some(error.to_string());
                        self.plugin = None;
                    }
                }
            }
            if self.fault.is_some() {
                effective = Controls {
                    emergency: true,
                    ..Default::default()
                };
            }
            self.actual = effective;
            effective
        })?;
        if let Some(result) = self
            .world
            .train_mut(self.id)
            .and_then(Train::take_request_result)
        {
            self.audio.request_stop(&result);
            if let openbve_sim::RequestResult::Pass(text) | openbve_sim::RequestResult::Stop(text) =
                result
                && !text.is_empty()
            {
                self.ui.notice = Some((self.ui.elapsed + 10., text));
            }
        }
        if let Some(control) = self.world.take_player_jump() {
            self.finish_jump(control)?;
            // Discard elapsed time from the pre-jump frame. advance consumes this tick.
            self.remainder = 1.;
            return Ok(());
        }
        if let Some(plugin) = &self.plugin {
            self.world.apply_wayside(&plugin.wayside);
            let player = self
                .world
                .train_mut(self.id)
                .context("missing player train")?;
            player.set_constant_speed(plugin.returned.const_speed);
            player.doors.unlocked = plugin.unlocked();
        }
        for b in self.world.drain_beacons() {
            if b.train == self.id {
                self.beacons += 1;
                if b.kind == 21 {
                    self.ui.legacy_rain = Some(b.data.clamp(0, 100));
                }
                if let Some(plugin) = &mut self.plugin {
                    plugin.beacon(b);
                }
            }
        }
        let t = self.world.train(self.id).context("missing player train")?;
        self.actual = t.supervised_controls(self.actual);
        if let StationState::Completed(station) = t.station()
            && self.ui.boarding_complete.is_none_or(|(i, _)| i != station)
        {
            self.ui.boarding_complete = Some((station, self.world.time()));
        }
        self.max_speed = self.max_speed.max(t.speed().abs());
        if self.ui.readout.automatic && !self.ui.expert {
            let now = self.ui.elapsed;
            self.ui
                .readout
                .signal(self.route, &self.world, t.position(), now, false);
            self.ui
                .readout
                .station(self.route, t.position(), now, false);
        }
        let eye = self.camera_pose(t, 1.)?.0;
        if self.trace_cab_motion
            && self.camera == Camera::Cab
            && self.world.ticks().is_multiple_of(12)
        {
            crate::scene::trace_motion(
                &self.world,
                t,
                self.world.ticks(),
                self.display.has_animated_cab(),
                eye,
            )?;
        }
        self.audio.handles(self.controls, self.actual);
        self.audio.set_camera(self.camera, eye.orientation.side);
        self.audio.platform_tick(t, time, eye.position.0);
        if let Some(page) = self.display.speakers() {
            let host = crate::assets::Inputs::for_sound(
                t,
                eye.position.0,
                time,
                self.plugin.as_ref().map(|p| p.panel.as_slice()),
                self.actual,
            );
            self.audio
                .world_tick(page, &host, self.route, eye.position.0)?;
        }
        self.audio
            .traffic_tick(self.world.scripted(), self.route, eye.position.0);
        self.audio.tick(t, self.route, eye.position.0)?;
        Ok(())
    }
    pub fn advance(&mut self, dt: f64) -> Result<()> {
        if let Err(error) = self.display.begin_simulation() {
            self.fallback(error)?;
        }
        if self.ui.paused() {
            self.audio.flush_output();
            return Ok(());
        }
        if self.preferences.get("interface", "kioskMode") == Some("true")
            && !self.automatic
            && self.trial.is_none()
            && self.benchmark.is_none()
        {
            self.idle_seconds += dt;
            let timeout = self
                .preferences
                .get("interface", "kioskModeTimer")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(300.);
            if self.idle_seconds > timeout {
                self.camera_action(Action::Camera(Camera::Cab))?;
                self.automatic = true;
                self.idle_seconds = 0.;
            }
        }
        self.ui.elapsed += dt;
        let requested = self.requested_time_factor()?;
        // Track and fly-by views stream around a stationary camera. That
        // page's distance from the moving train must not pause simulation.
        let coverage = self
            .display
            .coverage()
            .filter(|_| self.camera != Camera::Track);
        let factor = if let Some(page) = &coverage {
            let train = self.train()?;
            let pos = train.position();
            let speed = train.speed();
            let factor = page.time_factor(pos, speed, requested);
            if factor > 0. && page.leaving(pos, speed) {
                0.
            } else {
                factor
            }
        } else {
            requested
        };
        self.ui.waiting_for_scenery = factor == 0.;
        if let Some(run) = &mut self.trial {
            run.factor = factor;
        }
        self.remainder += dt * f64::from(HZ) * factor;
        #[cfg(windows)]
        self.audio.synchronize(self.remainder as usize);
        while self.remainder >= 1. {
            self.tick()?;
            self.remainder -= 1.;
            if self.trial_finished() {
                break;
            }
            // A user can configure up to 100x acceleration. Recheck within
            // that frame so even a large timestep cannot cross the overlap.
            if let Some(page) = &coverage {
                let train = self.train()?;
                let pos = train.position();
                let speed = train.speed();
                let next = if page.leaving(pos, speed) {
                    0.
                } else {
                    page.time_factor(pos, speed, factor)
                };
                if next < factor {
                    self.remainder = self.remainder.fract();
                    break;
                }
            }
        }
        Ok(())
    }
    fn requested_time_factor(&self) -> Result<f64> {
        Ok(if let Some(run) = &self.trial {
            run.rate(self.train()?)
        } else if self.ui.fast {
            self.time_factor
        } else {
            1.
        })
    }
    fn fallback(&mut self, error: anyhow::Error) -> Result<()> {
        if !self.display.recover_temporal(&error) {
            return Err(error);
        }
        self.ui.temporal_error = Some(crate::temporal_warning(&error));
        Ok(())
    }
    pub fn view(&mut self, output: Output) -> Result<View> {
        match self.draw_view(output.clone()) {
            Ok(v) => Ok(v),
            Err(e) => {
                self.fallback(e)?;
                self.draw_view(output)
            }
        }
    }
    fn draw_view(&mut self, output: Output) -> Result<View> {
        let error = self.audio.diagnostic();
        if error != self.ui.audio_error
            && let Some(e) = &error
        {
            crate::debug::log(crate::debug::Level::Warn, "audio", e);
        }
        self.ui.audio_error = error;
        let speed_factor = self.requested_time_factor()?;
        let train = self.world.train(self.id).context("missing player train")?;
        crate::crash::position(train.position());
        let mode =
            self.display
                .prepare_view(train, self.camera, self.anchor, speed_factor, &output)?;
        let t = self.train()?;
        let (eye, zoom) = self.pose_for_mode(t, self.remainder, mode)?;
        let cab_car = self.cab_car(t);
        let c = self.actual;
        let mut diagnostics = vec![
            format!(
                "{}  {:.1} KM/H  {:.1} M",
                self.label,
                t.speed() * 3.6,
                t.position()
            ),
            format!(
                "{} {:?} P{} B{} {}  EFFECTIVE P{} B{} {}  TICK {}",
                if self.automatic { "AI" } else { "MAN" },
                self.controls.direction,
                self.controls.power,
                self.controls.brake,
                if self.controls.emergency {
                    "EB"
                } else if self.controls.hold {
                    "HLD"
                } else {
                    ""
                },
                c.power,
                c.brake,
                if c.emergency {
                    "EB"
                } else if c.hold {
                    "HLD"
                } else {
                    ""
                },
                self.world.ticks()
            ),
            format!(
                "{:?}  DOORS {:.0}% {:.0}%",
                t.station(),
                t.doors.fraction()[0] * 100.,
                t.doors.fraction()[1] * 100.
            ),
        ];
        if let Some(error) = &self.fault {
            diagnostics.push(format!("ATS FAILED {error}"));
        } else if let Some(plugin) = &self.plugin {
            diagnostics.push(format!(
                "ATS {}   {} calls   {} panel slots",
                plugin.name(),
                plugin.calls,
                plugin.panel.len()
            ));
            if plugin.name().eq_ignore_ascii_case("TGMTNetBridge.dll")
                && let Some(values) = plugin.panel.get(..79)
            {
                diagnostics.push(format!(
                    "TGMT desk[70]={}  target[41]={}  station[45]={}  start[77]={}  EB[78]={}",
                    values[70], values[41], values[45], values[77], values[78]
                ));
            }
        } else {
            diagnostics.push("ATS inactive".to_owned());
        }
        if self.ui.interface == crate::overlay::Interface::Debug {
            let t = self.timings;
            let pso = self.display.pipeline_cache_stats();
            let rebar = self.display.rebar_stats();
            diagnostics.push(format!(
                "PSO cache   hits {}   misses {}   precompiled {}   init {:.1} ms",
                pso.pso_hits, pso.pso_misses, pso.precompiled_shader_hits, pso.init_ms
            ));
            diagnostics.push(format!(
                "ReBAR {}   ring {} MiB   uploaded {} MiB ({} transfers)",
                rebar.mode.as_str(),
                rebar.ring_bytes >> 20,
                rebar.uploaded_bytes >> 20,
                rebar.uploads
            ));
            diagnostics.push(format!(
                "Async texture copies   CPU {:.2}   GPU {:.2} ms",
                t.stream_cpu_ms, t.stream_gpu_ms
            ));
            for (i, label) in openbve_rhi::profile::LABELS.iter().enumerate() {
                let gpu = t
                    .gpu
                    .filter(|_| openbve_rhi::profile::GPU_PASSES.contains(&i))
                    .map_or_else(|| "--".to_owned(), |(_, g)| format!("{:.2}", g[i]));
                diagnostics.push(format!("{label}   CPU {:.2}   GPU {gpu} ms", t.cpu[i]));
            }
        }
        if let Output::Window { extent, .. } = &output {
            self.extent = *extent;
        }
        let [width, height] = self.extent;
        let mut view = View {
            pixels: Vec::new(),
            width,
            height,
            camera: mode,
            diagnostics,
        };
        view.pixels = self.display.draw(
            Viewpoint {
                wiper_speed: self.wiper_speed,
                cab_car,
                panel_transform: self.panel_transform(),
                controls: self.controls,
                ui: &self.ui,
                automatic: self.automatic,
                zoom,
                panel: self.plugin.as_ref().map(|p| p.panel.as_slice()),
                world: &self.world,
                id: self.id,
                eye,
                mode,
                track_anchor: (mode == Camera::Track).then_some(self.anchor),
                timetable: self.timetable,
                alpha: self.remainder,
            },
            &view,
            output,
        )?;
        Ok(view)
    }
    pub fn headless(
        &mut self,
        n: u64,
        hz: u32,
        dump: Option<&std::path::Path>,
        preview: Option<&str>,
    ) -> Result<()> {
        if let Some(kind @ ("departure" | "hmi" | "drm" | "motion")) = preview {
            return self.departure(dump.context("missing PNG output")?, kind);
        }
        if preview == Some("hold") {
            anyhow::ensure!(
                self.is_single() && self.train()?.specification().devices.hold_brake,
                "hold preview requires a single-handle train fitted with a hold brake"
            );
            self.controls = Controls::default();
            self.input(Action::BrakeUp)?;
            anyhow::ensure!(self.controls.hold, "combined handle did not enter hold");
        } else {
            self.input(Action::ToggleAi)?;
        }
        match preview {
            Some("ats") => self.ui.ats_debug = true,
            Some("instruments") => {
                self.ui.clock = true;
                self.toggle_fast();
            }
            Some("route-info") => self.ui.route_info.cycle(),
            _ => {}
        }
        if preview == Some("live-options") {
            self.ui.menu = crate::overlay::Menu::Main;
            self.ui.selected = 4;
            self.menu_key(winit::keyboard::KeyCode::Enter)?;
        }
        if preview == Some("timetable") {
            self.timetable = true;
            self.ui.paper = true;
        }
        if preview == Some("jump") {
            self.ui.menu = crate::overlay::Menu::Jump;
            self.ui.selected = 1;
        }
        let mut covered = 0usize;
        let mut hud = Vec::new();
        let profile = std::env::var_os("OPENBVE_PAGE_PROFILE").is_some();
        let mut target = 0u128;
        for frame in 1..=n {
            let clock = std::time::Instant::now();
            if !self.debug.hold {
                self.service_debug(false);
            }
            self.begin_profile()?;
            // Exercise a real change of view after the first resident cab frame.
            if matches!(
                preview,
                Some(
                    "exterior"
                        | "carriage"
                        | "stickers"
                        | "saloon"
                        | "broadside"
                        | "door-detail"
                        | "return-cab"
                )
            ) && frame == n.min(2)
            {
                self.input(Action::Camera(Camera::Exterior))?;
                if let Some(
                    side @ ("carriage" | "stickers" | "saloon" | "broadside" | "door-detail"),
                ) = preview
                {
                    self.capture_side(side)?;
                }
            }
            if preview == Some("return-cab") && frame == n.min(3) {
                self.input(Action::Camera(Camera::Cab))?;
            }
            // Integer scheduling also supports display rates above the simulation rate.
            if self.ui.pause {
                target = u128::from(self.world.ticks()) * u128::from(hz);
            } else {
                target += u128::from(HZ);
            }
            while u128::from(self.world.ticks()) < target / u128::from(hz) {
                self.tick()?;
                if let Some(fault) = &self.fault {
                    anyhow::bail!("ATS failed: {fault}");
                }
            }
            self.ui.elapsed = target as f64 / (f64::from(hz) * f64::from(HZ));
            self.remainder = (target % u128::from(hz)) as f64 / f64::from(hz);
            if frame == n && preview == Some("switches") {
                self.toggle_switch_map()?;
            }
            let start = profile.then(std::time::Instant::now);
            let view = self.view(if preview.is_some() && frame == n {
                Output::Composited
            } else {
                Output::Readback
            })?;
            self.timings = openbve_rhi::profile::finish();
            self.record_frame(clock.elapsed().as_secs_f64());
            if let Some(start) = start {
                eprintln!(
                    "Frame {frame} render+readback {:.3} ms",
                    start.elapsed().as_secs_f64() * 1000.
                );
            }
            covered += view.pixels.iter().filter(|&&p| p != 0x94c5ed).count();
            if frame == n {
                if let Some(path) = dump {
                    let pixels: Vec<_> = view
                        .pixels
                        .iter()
                        .flat_map(|p| {
                            let [_, r, g, b] = p.to_be_bytes();
                            [r, g, b]
                        })
                        .collect();
                    image::save_buffer_with_format(
                        path,
                        &pixels,
                        view.width,
                        view.height,
                        image::ColorType::Rgb8,
                        image::ImageFormat::Png,
                    )
                    .with_context(|| format!("saving {}", path.display()))?;
                }
                view.compose([640, 360], &mut hud, Some(hz.into()))?;
            }
        }
        if self.debug.hold {
            self.ui.pause = true;
            crate::debug::info(
                "sim",
                "Headless debug ready. Use resume via pause or finish with quit.",
            );
            while self.debug.hold {
                if !self.service_debug(self.ui.pause) && self.ui.pause {
                    continue;
                }
                if !self.debug.hold {
                    break;
                }
                let start = std::time::Instant::now();
                self.begin_profile()?;
                self.advance(1. / f64::from(hz))?;
                self.view(Output::Debug)?;
                self.timings = openbve_rhi::profile::finish();
                self.record_frame(start.elapsed().as_secs_f64());
            }
        }
        let t = self.train()?;
        let station = match t.station() {
            StationState::Boarding { station, .. } => self
                .route
                .stations
                .get(station)
                .map_or("-", |s| s.name.as_str()),
            _ => "-",
        };
        println!(
            "{} frames={n} ticks={} position={:.6} speed={:.6} max_speed={:.6} boarding={} doors={:?} beacons={} plugin_calls={} panel0={} samples={} peak={:.6} covered={covered}",
            self.label,
            self.world.ticks(),
            t.position(),
            t.speed(),
            self.max_speed,
            station,
            t.doors.fraction(),
            self.beacons,
            self.plugin.as_ref().map_or(0, |p| p.calls),
            self.plugin
                .as_ref()
                .and_then(|p| p.panel.first())
                .copied()
                .unwrap_or_default(),
            self.audio.samples,
            self.audio.peak
        );
        if let Some(plugin) = self.plugin.take() {
            if preview == Some("hud") {
                eprintln!(
                    "{} active panel slots (index, value): {:?}",
                    plugin.name(),
                    plugin
                        .panel
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|&(_, v)| v != 0)
                        .take(128)
                        .collect::<Vec<_>>()
                );
            }
            plugin.unload()?;
        }
        Ok(())
    }
}

impl Engine<'_> {
    pub fn is_single(&self) -> bool {
        self.world.train(self.id).is_some_and(|t| {
            t.specification().handles.kind == openbve_formats::train::HandleType::Single
        })
    }
    pub fn jump(&mut self, index: usize, initial: bool) -> Result<()> {
        let c = if initial {
            let c = self.world.initialize_station(self.id, index)?;
            if self.route.settings.change.is_some() {
                self.world
                    .set_driver(self.id, Driver::Manual(self.controls));
                self.controls
            } else {
                c
            }
        } else {
            self.world.jump(self.id, index)?
        };
        self.finish_jump(c)
    }
    fn finish_jump(&mut self, c: Controls) -> Result<()> {
        let destination = self.train()?.position();
        self.display.reposition_for(destination);
        self.audio.flush_output();
        self.audio.reset_announcements();
        self.actual = c;
        self.controls = c;
        self.automatic = false;
        self.remainder = 0.;
        self.camera = Camera::Cab;
        self.car = self.train()?.specification().cab.car.0;
        self.anchor = camera::track_anchor(self.train()?);
        self.rig = Default::default();
        self.offset_cab(self.cab_offset);
        self.fly_by = false;
        self.fly_zoom = false;
        self.lookahead = false;
        self.ui.hide_cab = false;
        self.ui.legacy_rain = None;
        self.ui.boarding_complete = None;
        self.ui.notice = None;
        self.ui.reset_notices();
        if let Some(p) = &mut self.plugin {
            p.initialize();
        }
        for b in self.world.drain_beacons() {
            if b.train == self.id {
                self.beacons += 1;
                if b.kind == 21 {
                    self.ui.legacy_rain = Some(b.data.clamp(0, 100));
                }
                if let Some(p) = &mut self.plugin {
                    p.beacon(b);
                }
            }
        }
        Ok(())
    }
    #[cfg(all(windows, test))]
    pub fn live_state(&self) -> (u64, serde_json::Value) {
        (self.world.ticks(), self.display.state())
    }
    pub fn preferences(&mut self, config: crate::Config) {
        self.preferences = config;
    }
    pub fn apply_live(&mut self, mut config: crate::Config) -> Result<()> {
        crate::hardware::sanitize(&mut config, crate::hardware::current())?;
        let mode = self.display.update_options(&config)?;
        if let Some(warning) = self.display.inspector().warning.take() {
            self.ui.temporal_error = Some(warning);
        }
        self.world.collisions = config.get("simulation", "collisions") != Some("false");
        self.audio.apply_preferences(&config);
        let t = self.world.train_mut(self.id).context("missing player")?;
        t.configure_roll(
            config.get("simulation", "toppling") != Some("false"),
            config.get("simulation", "derailments") != Some("false"),
        );
        t.configure_loading_sway(config.get("simulation", "loadingsway") == Some("true"));
        self.axis_emergency = config.get("controls", "joystickAxisEB") != Some("false");
        self.time_factor = config
            .get("simulation", "acceleratedtimefactor")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(5)
            .clamp(2, 100) as f64;
        self.cab_sway = config.get("simulation", "cabSway") != Some("false");
        self.ui.console.disabled = config.get("verbosity", "terminal") == Some("false");
        let cache_enabled = config
            .get("cache", "enabled")
            .is_none_or(|v| !v.eq_ignore_ascii_case("false"));
        let cache_max_mib = config
            .get("cache", "maxMib")
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(4096, |v| v.clamp(256, 65_536));
        openbve_rhi::cache::update(|c| {
            c.enabled = cache_enabled;
            c.max_mib = cache_max_mib;
        });
        crate::sync_derived_cache();
        crate::prune_cache_quota("live-apply");
        self.label = format!(
            "{} {mode}",
            self.label.split_whitespace().next().unwrap_or_default()
        );
        crate::crash::update_settings(&config);
        self.preferences = config;
        Ok(())
    }
    pub fn needs_loading(&mut self) -> Result<bool> {
        let z = if self.camera == Camera::Track {
            self.anchor
        } else {
            self.train()?.position()
        };
        Ok(self
            .display
            .ensure_camera_page(z, self.camera != Camera::Cab))
    }
    pub fn preload(&mut self, window: std::sync::Arc<winit::window::Window>) -> Result<bool> {
        let t = self.world.train(self.id).context("missing train")?;
        self.display.loading(
            t,
            self.camera,
            (self.camera == Camera::Track).then_some(self.anchor),
            window,
        )
    }
    pub fn review(&self, names: &[String; 2]) -> Result<()> {
        use std::fmt::Write;
        let Some(score) = self.world.score(self.id) else {
            return Ok(());
        };
        let mut text = format!(
            "{}\t{}\t{}\t{}\t{:.1}%\n",
            names[0],
            names[1],
            score.current,
            score.maximum,
            score.rating() * 100.
        );
        for e in &score.events {
            writeln!(
                text,
                "{:.1}\t{:.2}\t{:+}\t{:?}",
                e.time, e.position.0, e.points, e.kind
            )?;
        }
        for s in &score.stops {
            writeln!(
                text,
                "-\t{:.2}\t-\tStation {} | arrival {:?} s | departure {:?} s",
                s.offset,
                s.station + 1,
                s.arrival_delta,
                s.departure_delta
            )?;
        }
        let mut log =
            String::from("time\tposition_m\tspeed_mps\tacceleration_mps2\tdriver\tsafety\n");
        for e in &score.black_box {
            writeln!(
                log,
                "{}\t{}\t{}\t{}\t{:?}\t{:?}",
                e.time, e.position.0, e.speed, e.acceleration, e.driver, e.safety
            )?;
        }
        let root = crate::ui::settings();
        std::fs::create_dir_all(&root)?;
        std::fs::write(root.join("review.tsv"), text)?;
        if crate::ui::options()?
            .get("simulation", "blackbox")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        {
            std::fs::write(root.join("blackbox.tsv"), log)?;
        }
        Ok(())
    }
    pub fn menu_key(&mut self, key: winit::keyboard::KeyCode) -> Result<Option<crate::Next>> {
        use crate::overlay::{Menu, stops};
        use winit::keyboard::KeyCode::*;
        let stations = stops(self.route, self.train()?);
        let pos = self.train()?.position();
        let ui = &mut self.ui;
        let max = match ui.menu {
            Menu::Jump => stations.len(),
            Menu::Controls => ui.commands.len() + 1,
            Menu::Reset | Menu::Quit => 1,
            Menu::Errors => (ui.load_log.get().map_or(0, Vec::len)
                + usize::from(ui.temporal_error.is_some())
                + usize::from(ui.audio_error.is_some()))
            .saturating_sub(1),
            _ => 5,
        };
        match key {
            Escape => {
                ui.menu = match ui.menu {
                    Menu::Hidden => Menu::Main,
                    Menu::Jump | Menu::Controls => Menu::Main,
                    Menu::Assign | Menu::Reset => Menu::Controls,
                    _ => Menu::Hidden,
                };
                ui.selected = 0;
            }
            F9 => {
                ui.menu = if ui.menu == Menu::Errors {
                    Menu::Hidden
                } else {
                    Menu::Errors
                };
                ui.selected = 0;
            }
            Pause => ui.pause = !ui.pause,
            ArrowUp | PageUp => {
                ui.selected = ui
                    .selected
                    .saturating_sub(if key == PageUp { 8 } else { 1 })
            }
            ArrowDown | PageDown => {
                ui.selected = (ui.selected + if key == PageDown { 8 } else { 1 }).min(max)
            }
            Enter | NumpadEnter => match (ui.menu, ui.selected) {
                (Menu::Main, 0) => {
                    ui.pause = false;
                    ui.menu = Menu::Hidden;
                }
                (Menu::Main, 1) => {
                    ui.menu = Menu::Jump;
                    ui.selected = stations
                        .iter()
                        .position(|&i| self.route.stations[i].position.0 > pos)
                        .map_or(0, |i| i + 1);
                }
                (Menu::Main, 2) => return Ok(Some(crate::Next::Menu(false))),
                (Menu::Main, 3) => {
                    ui.menu = Menu::Controls;
                    ui.selected = 0;
                }
                (Menu::Controls, 0) => {
                    ui.menu = Menu::Main;
                    ui.selected = 3;
                }
                (Menu::Controls, 1) => {
                    ui.menu = Menu::Reset;
                    ui.selected = 0;
                }
                (Menu::Controls, _) => ui.menu = Menu::Assign,
                (Menu::Reset, _) => {
                    ui.menu = Menu::Controls;
                    ui.selected = 1;
                }
                (Menu::Main, 4) => {
                    ui.options = Some(std::cell::RefCell::new(crate::launcher::Form::in_game(
                        self.preferences.clone(),
                        crate::ui::controls()?,
                    )?));
                }
                (Menu::Main, 5) => {
                    ui.menu = Menu::Quit;
                    ui.selected = 0;
                }
                (Menu::Quit, 1) => return Ok(Some(crate::Next::Exit)),
                (Menu::Jump, 0) => ui.menu = Menu::Main,
                (Menu::Jump, n) => {
                    if let Some(&station) = stations.get(n - 1) {
                        ui.pause = false;
                        ui.menu = Menu::Hidden;
                        self.jump(station, false)?;
                    }
                }
                _ => ui.menu = Menu::Hidden,
            },
            _ => {}
        }
        Ok(None)
    }
    pub fn timetable_open(&self) -> bool {
        self.timetable
    }
}

impl Engine<'_> {
    /// In this verification mode the input sequence is time based. Only the
    /// actual ATS handles and physics can make the train move.
    fn departure(&mut self, path: &std::path::Path, kind: &str) -> Result<()> {
        use crate::safety::replay::{self, Command};
        let hmi = kind == "hmi";
        let motion = kind == "motion";
        let drm = kind == "drm";
        let paced = kind == "departure";
        anyhow::ensure!(
            self.plugin.is_some(),
            "departure capture requires active train plugins"
        );
        let first = self
            .route
            .stations
            .iter()
            .find(|s| matches!(s.name.trim(), "TUM" | "LOW"))
            .context("departure requires TMLDN or EAL2024")?;
        let tml = first.name.trim() == "TUM";
        let hz = u64::from(HZ);
        // Capture the powered Lo Wu desk at 10:32:28 after initialization.
        let still_tick = if hmi && !tml {
            28 * hz
        } else if drm {
            5 * hz
        } else {
            hz
        };
        let go = replay::launch(tml);
        let initial = self.beacons;
        let mut panel = Vec::new();
        let mut still = None;
        let mut proof = None;
        let mut changes = 0;
        let mut sounds = 0;
        let mut filtered = 0;
        let mut page_ms = Vec::new();
        let mut before = None;
        let mut swaps = 0;
        self.ui.monitor = paced || motion;
        self.trace_cab_motion |= motion;
        let start = self.train()?.position();
        if drm {
            self.input(Action::Camera(Camera::Exterior))?;
            self.capture_side("carriage")?;
        }
        let mut started = None;
        let mut lag = 0f64;
        let duration = if motion { 240 } else { 130 };
        for tick in 0..go + duration * hz {
            for action in replay::actions(tml, tick) {
                match action {
                    Command::Close => self
                        .world
                        .train_mut(self.id)
                        .context("train")?
                        .doors
                        .close(Side::Both),
                    Command::Controls(c) => self.controls = c,
                    Command::Key(k, v) => self.input(Action::Key(k, v))?,
                }
            }
            let p = self.plugin.as_ref().context("plugin detached")?;
            let old_sound = p.sound;
            self.tick()?;
            let p = self
                .plugin
                .as_ref()
                .with_context(|| format!("ATS detached {:?}", self.fault))?;
            if p.sound != old_sound {
                sounds += 1;
            }
            if self.actual != self.controls {
                filtered += 1;
            }
            if panel != p.panel {
                changes += 1;
                panel.clone_from(&p.panel);
            }
            self.ui.elapsed = tick as f64 / hz as f64;
            if motion && tick == still_tick {
                // Prime the real animated cab before the first motion sample.
                self.view(Output::Capture)?;
            }
            let train = self.train()?;
            let body = train.driver_motion(1.);
            let accelerating =
                motion && still.is_none() && train.acceleration() > 0.2 && body.pitch > 0.003;
            let braking = motion
                && still.is_some()
                && train.speed() > 5.
                && train.acceleration() < -0.2
                && body.pitch < -0.003;
            if accelerating || braking {
                eprintln!(
                    "F1 capture tick={} z_m={:.2} speed_kmh={:.2} accel_mps2={:.3} driver_pitch_mrad={:.3} driver_roll_mrad={:.3} brake={}",
                    self.world.ticks(),
                    train.position(),
                    train.speed() * 3.6,
                    train.acceleration(),
                    body.pitch * 1000.,
                    body.roll * 1000.,
                    self.actual.brake
                );
                // Sparse snapshots can be kilometres apart without window
                // frames pumping the intervening pages.
                if braking {
                    self.display.reposition();
                }
            }
            if (!motion && tick == still_tick) || accelerating {
                let frame = self.view(Output::Capture)?;
                if hmi {
                    self.audit_hmi("standstill")?;
                }
                still = Some((panel.clone(), frame));
            } else if braking
                || (!motion && tick > go && proof.is_none() && self.train()?.speed() >= 5.)
            {
                // Sample the over-door map after clearing the platform.
                // The plugin must see the same 120 Hz inputs as the cab test.
                if drm && self.train()?.position() < start + 200. {
                    continue;
                }
                // The digital gauge floors the perceived speed to whole km/h.
                let driver = self.train()?.specification().cab.car;
                if hmi
                    && self
                        .train()?
                        .cars()
                        .get(driver.0)
                        .context("driver")?
                        .perceived_speed
                        < 5.
                {
                    continue;
                }
                let (old, image) = still.take().context("missing standstill")?;
                let moving = self.view(Output::Capture)?;
                let [w, h] = self.extent.map(|d| d as usize);
                let changed = |left: usize, top: usize, right: usize, bottom: usize| {
                    (top..bottom)
                        .flat_map(|y| y * w + left..y * w + right)
                        .filter(|&i| image.pixels[i] != moving.pixels[i])
                        .count()
                };
                let cab = changed(w / 8, h / 4, w * 7 / 8, h * 7 / 8);
                let slots = old
                    .iter()
                    .zip(&panel)
                    .take(256)
                    .filter(|(a, b)| a != b)
                    .count();
                let mut bytes = Vec::with_capacity(6 * w * h);
                for (a, b) in image
                    .pixels
                    .chunks_exact(w)
                    .zip(moving.pixels.chunks_exact(w))
                {
                    for word in a.iter().chain(b) {
                        bytes.extend(&word.to_be_bytes()[1..]);
                    }
                }
                image::save_buffer_with_format(
                    path,
                    &bytes,
                    (w * 2) as u32,
                    h as u32,
                    image::ColorType::Rgb8,
                    image::ImageFormat::Png,
                )?;
                if motion {
                    anyhow::ensure!(slots > 0 && cab > 0, "static motion capture");
                    return self.plugin.take().context("plugin unavailable")?.unload();
                }
                if drm {
                    let slot = if tml { 22 } else { 90 };
                    // Reject small changes in ray noise or camera rounding.
                    // The display is above the opening, so moving doors and
                    // passing scenery cannot make a stale station sign pass.
                    let map = (h / 10..h / 3)
                        .flat_map(|y| y * w + w / 4..y * w + w * 3 / 4)
                        .filter(|&i| {
                            image.pixels[i].to_be_bytes()[1..]
                                .iter()
                                .zip(&moving.pixels[i].to_be_bytes()[1..])
                                .any(|(a, b)| a.abs_diff(*b) > 32)
                        })
                        .count();
                    let train = self.train()?;
                    eprintln!(
                        "DRM capture at {:.1} m, {:.1} km/h, destination {:?}, panel[{slot}] {:?} -> {:?}, {} beacons, {map} changed pixels in map region",
                        train.position(),
                        train.speed() * 3.6,
                        self.world.destination(self.id),
                        old.get(slot),
                        panel.get(slot),
                        self.beacons - initial
                    );
                    anyhow::ensure!(
                        slots > 0 && map > w * h / 1000,
                        "static map region or ATS data"
                    );
                    return self.plugin.take().context("plugin unavailable")?.unload();
                }
                if hmi {
                    eprintln!("Changed panel slots={slots} central image pixels={cab}");
                    self.audit_hmi("moving")?;
                    anyhow::ensure!(slots > 0 && cab > 0, "static cab or ATS data");
                    return self.plugin.take().context("plugin unavailable")?.unload();
                }
                let lamps = changed(w - 41, h - 40, w - 8, h - 29);
                eprintln!(
                    "Motion speed={:.2} m/s, panel slots={slots}, cab region changed pixels={cab}, lamps region={lamps}",
                    self.train()?.speed()
                );
                proof = Some(slots > 0 && cab > 0 && lamps > 0);
            }
            if paced && tick >= go - 20 * hz && tick % 2 == 0 {
                // Give the asynchronous loader the same lookahead as a real
                // train, while skipping static waiting time before departure.
                let origin = *started.get_or_insert_with(std::time::Instant::now);
                let due =
                    std::time::Duration::from_secs_f64((tick + 20 * hz - go) as f64 / hz as f64);
                std::thread::sleep(due.saturating_sub(origin.elapsed()));
                let start = std::time::Instant::now();
                let center = self
                    .display
                    .pump(self.world.train(self.id).context("train")?)?;
                lag = lag.max((self.train()?.position() - center).abs());
                page_ms.push(start.elapsed().as_secs_f64() * 1000.);
                if before.replace(center).is_some_and(|prev| prev != center) {
                    swaps += 1;
                }
            }
        }
        anyhow::ensure!(
            paced && !page_ms.is_empty(),
            "train did not reach the departure capture point"
        );
        page_ms.sort_by(f64::total_cmp);
        let beacons = self.beacons - initial;
        println!(
            "calls={} beacons={beacons} filtered={filtered} panel changes={changes} sound changes={sounds} max={:.3} m/s position={:.1} page swaps={swaps} max page offset={lag:.1} m pump p99={:.3} ms max={:.3} ms",
            self.plugin.as_ref().context("plugin")?.calls,
            self.max_speed,
            self.train()?.position(),
            page_ms[page_ms.len() * 99 / 100],
            page_ms.last().copied().unwrap_or_default()
        );
        anyhow::ensure!(
            swaps > 0 && beacons >= 2 && sounds > 0 && filtered > 0 && proof == Some(true),
            "incomplete departure"
        );
        self.plugin
            .take()
            .context("plugin unavailable at shutdown")?
            .unload()?;
        Ok(())
    }
}

#[cfg(test)]
mod notch_tests {
    use super::*;
    use openbve_formats::train::HandleType::*;

    #[test]
    fn absolute_notches_respect_driver_limits_and_interlocks() {
        let mut c = Controls {
            brake: 8,
            emergency: true,
            ..Default::default()
        };
        let mut h = DriverHandles {
            kind: Single,
            air: false,
            power: 4,
            brake: 7,
            reverse: false,
        };
        h.power(&mut c, 9);
        assert_eq!((c.brake, c.power, c.emergency), (0, 4, false));
        h.brake(&mut c, 10);
        assert_eq!((c.brake, c.power), (7, 0));
        h.kind = Twin;
        h.power(&mut c, 3);
        assert_eq!((c.brake, c.power), (7, 3));
        h.kind = InterlockedTwin;
        h.power(&mut c, 4);
        assert_eq!(c.power, 0);
        h.air = true;
        c.hold = true;
        c.emergency = true;
        h.brake(&mut c, 9);
        assert_eq!((c.brake, c.hold, c.emergency), (2, false, false));
        h.brake(&mut c, 1);
        assert_eq!(c.brake, 1);
        h.brake(&mut c, -2);
        assert_eq!(c.brake, 0);
        h.power(&mut c, 3);
        h.reverser(&mut c, -2);
        assert_eq!(c.direction, Direction::Reverse);
        h.kind = InterlockedReverser;
        h.reverser(&mut c, 1);
        assert_eq!(c.direction, Direction::Reverse);
        h.power(&mut c, 0);
        h.reverse = true;
        h.reverser(&mut c, -1);
        assert_eq!(c.direction, Direction::Forward);
    }
}
