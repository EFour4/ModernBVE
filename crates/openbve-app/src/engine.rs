mod hmi;
mod trial;
use crate::{
    desktop::{Output, View},
    safety::{Safety, brake_limit},
    scene::{self, Display, Viewpoint},
    sound::Soundscape,
};
use anyhow::{Context, Result};
use openbve_formats::route::{Route, Side};
use openbve_plugin_host::Event;
use openbve_sim::{Controls, Direction, Driver, HZ, StationState, Train, TrainId, World};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera {
    Cab,
    Exterior,
    Track,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Camera(Camera),
    PowerUp,
    PowerAxis(i16),
    BrakeAxis(i16),
    SingleAxis(i16),
    ReverserAxis(i8),
    PowerDown,
    BrakeUp,
    BrakeDown,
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
}

pub struct Engine<'a> {
    route: &'a Route,
    world: World<'a>,
    id: TrainId,
    controls: Controls,
    actual: Controls,
    automatic: bool,
    timetable: bool,
    wiper_speed: u8,
    time_factor: f64,
    axis_emergency: bool,
    timetable_mode: String,
    offset: glam::DVec3,
    restricted: bool,
    roll: f64,
    pub ui: crate::overlay::State,
    camera: Camera,
    car: usize,
    pan: [f64; 2],
    zoom: f64,
    fly_by: bool,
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

impl<'a> Engine<'a> {
    pub fn new(
        route: &'a Route,
        mut train: Train,
        plugin: Option<Safety>,
        audio: Soundscape,
        display: Box<dyn Display + 'a>,
        extent: [u32; 2],
        label: String,
    ) -> Self {
        let mut world = World::new(route);
        let controls = Controls {
            brake: brake_limit(train.specification()),
            ..Controls::default()
        };
        let settings = crate::ui::options().unwrap_or_default();
        let enabled = |key| {
            !settings
                .get("simulation", key)
                .is_some_and(|s| s.eq_ignore_ascii_case("false"))
        };
        train.configure_roll(enabled("toppling"), enabled("derailments"));
        let id = world.add(train, Driver::Manual(controls));
        Self {
            time_factor: settings
                .get("simulation", "acceleratedtimefactor")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(5)
                .clamp(1, 100) as f64,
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
            wiper_speed: 0,
            offset: glam::DVec3::ZERO,
            restricted: true,
            roll: 0.,
            ui: Default::default(),
            car: 0,
            pan: [0.; 2],
            zoom: 1.,
            fly_by: false,
            camera: Camera::Cab,
            anchor: 0.,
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
        }
    }
    fn train(&self) -> Result<&Train> {
        self.world.train(self.id).context("missing player train")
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
    pub fn set_cab_view(&mut self, [yaw, pitch, zoom]: [f64; 3]) {
        self.pan = [yaw.to_radians(), pitch.to_radians()];
        self.zoom = zoom;
    }
    pub fn input(&mut self, action: Action) -> Result<()> {
        use Action::*;
        let dat = self.train()?.specification();
        let car_width = dat.car.width;
        let hold = u32::from(dat.devices.hold_brake);
        let cab_x = dat.cab.position.x;
        let (power, brake) = (
            dat.handles.driver_power.min(dat.handles.power),
            brake_limit(dat).min(dat.handles.driver_brake),
        );
        let c = &mut self.controls;
        match action {
            PowerAxis(_) | BrakeAxis(_) | SingleAxis(_) | ReverserAxis(_) if self.automatic => {}
            ReverserAxis(v) => {
                if c.power == 0 {
                    c.direction = match v {
                        1 => Direction::Forward,
                        -1 => Direction::Reverse,
                        _ => Direction::Neutral,
                    }
                }
            }
            PowerAxis(v) => {
                c.power = (f64::from(v) * f64::from(power) / 32767.).round_ties_even() as u32
            }
            BrakeAxis(v) | SingleAxis(v) => {
                let signed = f64::from(v) / 32767.;
                let combined = matches!(action, SingleAxis(_));
                let b = if combined { -signed } else { signed };
                let requested = ((b * (f64::from(brake) + 1. + f64::from(hold))).round_ties_even()
                    as u32)
                    .saturating_sub(hold);
                if requested <= brake || self.axis_emergency {
                    c.emergency = requested > brake;
                    c.brake = requested.min(brake);
                    if combined {
                        c.power = (signed * f64::from(power)).round_ties_even() as u32;
                    }
                }
            }
            ReadSpeed | ReadSignal | ReadStation | ReadLimit => {
                let train = self.train()?;
                let front = train.position();
                let message = match action {
                    ReadSpeed => Some(format!("{:.1} km/h", train.speed() * 3.6)),
                    ReadSignal => self
                        .route
                        .sections
                        .iter()
                        .zip(self.world.signals())
                        .find(|(s, _)| s.position.0 > front)
                        .map(|(s, aspect)| {
                            format!(
                                "Signal {}   {:.0} m",
                                aspect.aspect_for(self.id),
                                s.position.0 - front
                            )
                        }),
                    ReadStation => crate::overlay::stops(self.route, train)
                        .into_iter()
                        .find_map(|index| {
                            let station = &self.route.stations[index];
                            let distance = train.station_stop(station)?.position.0 - front;
                            (distance > 0.).then(|| format!("{}   {distance:.0} m", station.name))
                        }),
                    _ => self.route.events.iter().find_map(|e| {
                        if let openbve_formats::route::Event::Limit { speed, rail, .. } = e.kind
                            && rail.0 == 0
                            && e.position.0 > front
                        {
                            Some(format!(
                                "{:.0} km/h   {:.0} m",
                                speed * 3.6,
                                e.position.0 - front
                            ))
                        } else {
                            None
                        }
                    }),
                };
                self.ui.notice =
                    Some((self.ui.elapsed + 10., message.unwrap_or_else(|| "—".into())));
            }
            ShowEvents => self.ui.show_events ^= true,
            CameraRestriction => self.restricted ^= true,
            HeadOut(side) => {
                self.camera = crate::Camera::Cab;
                self.offset =
                    glam::DVec3::new(f64::from(side) * (car_width * 0.5 + 0.2) - cab_x, 0., 0.);
                self.pan = [std::f64::consts::PI, 0.];
                self.roll = 0.;
            }
            Camera(_) | ResetCamera => {
                self.fly_by = false;
                self.zoom = 1.;
                self.pan = [0.; 2];
                self.offset = glam::DVec3::ZERO;
                self.roll = 0.;
                if let Camera(mode) = action {
                    self.camera = mode;
                }
                self.anchor = self.train()?.position() + 25.;
            }
            Move(by) => {
                self.offset += glam::DVec3::from_array(by.map(f64::from)) * 0.1;
                if self.camera == crate::Camera::Cab && self.restricted {
                    let half = car_width.abs() * 0.5;
                    self.offset.x = (cab_x + self.offset.x).clamp(-half, half) - cab_x;
                }
            }
            Roll(delta) => self.roll += f64::from(delta) * 0.04,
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
            ToggleMute => self.audio.muted = !self.audio.muted,
            ToggleConstantSpeed => {
                let train = self
                    .world
                    .train_mut(self.id)
                    .context("missing player train")?;
                train.set_constant_speed(!train.constant_speed());
            }
            Pan(dx, dy) => {
                self.pan[0] += f64::from(dx) * 0.04;
                self.pan[1] = (self.pan[1] + f64::from(dy) * 0.04).clamp(-1.4, 1.4);
            }
            Zoom(delta) => self.zoom = (self.zoom * 1.1f64.powi(delta)).clamp(0.65, 5.),
            Car(delta) => {
                self.car = self
                    .car
                    .saturating_add_signed(delta as isize)
                    .min(self.train()?.cars().len().saturating_sub(1));
                self.camera = crate::Camera::Exterior;
            }
            FlyBy => {
                self.fly_by = self.camera == crate::Camera::Track && !self.fly_by;
                self.camera = crate::Camera::Track;
                self.anchor = self.train()?.position() + 45.;
            }
            PointOfInterest | PreviousPoint => {
                let pos = if self.camera == crate::Camera::Track {
                    self.anchor
                } else {
                    self.train()?.position()
                };
                self.camera = crate::Camera::Track;
                self.fly_by = false;
                self.anchor = if action == PreviousPoint {
                    self.route
                        .stations
                        .iter()
                        .rev()
                        .find(|s| s.position.0 < pos)
                        .map_or(pos - 10., |s| s.position.0)
                } else {
                    self.route
                        .stations
                        .iter()
                        .find(|s| s.position.0 > pos)
                        .map_or(pos + 10., |s| s.position.0)
                };
            }
            Neutral => {
                self.automatic = false;
                if c.emergency {
                    c.emergency = false
                } else if c.brake > 0 {
                    c.brake -= 1;
                } else {
                    c.power = c.power.saturating_sub(1);
                }
            }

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
                if t.doors.fraction()[index] > 0. {
                    t.doors.close(side);
                } else {
                    t.open_doors(side);
                }
            }
            Key(code, pressed) => {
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
                    PowerUp if !c.emergency && c.brake == 0 => {
                        c.power = c.power.saturating_add(1).min(power)
                    }
                    PowerDown => c.power = c.power.saturating_sub(1),
                    BrakeUp => {
                        c.power = 0;
                        c.brake = c.brake.saturating_add(1).min(brake);
                    }
                    BrakeDown if c.emergency => c.emergency = false,
                    BrakeDown => c.brake = c.brake.saturating_sub(1),
                    Emergency => {
                        c.power = 0;
                        c.brake = brake;
                        c.emergency = true;
                    }
                    Forward if c.power == 0 => {
                        c.direction = if c.direction == Direction::Reverse {
                            Direction::Neutral
                        } else {
                            Direction::Forward
                        }
                    }
                    Backward if c.power == 0 => {
                        c.direction = if c.direction == Direction::Forward {
                            Direction::Neutral
                        } else {
                            Direction::Reverse
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
    fn tick(&mut self) -> Result<()> {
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
        if let Some(plugin) = &self.plugin {
            self.world
                .train_mut(self.id)
                .context("missing player train")?
                .set_constant_speed(plugin.returned.const_speed);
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
        if let StationState::Completed(station) = t.station()
            && self.ui.boarding_complete.is_none_or(|(i, _)| i != station)
        {
            self.ui.boarding_complete = Some((station, self.world.time()));
        }
        self.max_speed = self.max_speed.max(t.speed().abs());
        let listener = scene::eye(self.route, t, self.camera, self.anchor, 1.)?
            .position
            .0;
        self.audio.tick(t, self.route, listener)?;
        Ok(())
    }
    pub fn advance(&mut self, dt: f64) -> Result<()> {
        self.display.begin_simulation()?;
        if self.ui.paused() {
            return Ok(());
        }
        self.ui.elapsed += dt;
        let requested = if let Some(run) = &self.trial {
            run.rate(self.train()?)
        } else if self.ui.fast {
            self.time_factor
        } else {
            1.
        };
        let coverage = self.display.coverage();
        let factor = if let Some(page) = &coverage {
            let train = self.train()?;
            page.time_factor(train.position(), train.speed(), requested)
        } else {
            requested
        };
        self.ui.waiting_for_scenery = factor == 0.;
        if let Some(run) = &mut self.trial {
            run.factor = factor;
        }
        self.remainder += dt * f64::from(HZ) * factor;
        while self.remainder >= 1. {
            self.tick()?;
            self.remainder -= 1.;
            if self.trial_finished() {
                break;
            }
            // A user can configure up to 100x acceleration. Recheck within
            // that frame so even a large timestep cannot cross the overlap.
            if factor > 1.
                && let Some(page) = &coverage
            {
                let train = self.train()?;
                if page.time_factor(train.position(), train.speed(), factor) < factor {
                    self.remainder = self.remainder.fract();
                    break;
                }
            }
        }
        Ok(())
    }
    pub fn view(&mut self, output: Output) -> Result<View> {
        let t = self.train()?;
        let anchor = if self.fly_by {
            t.position() + 25.
        } else {
            self.anchor
        };
        let mut eye = scene::eye(self.route, t, self.camera, anchor, self.remainder)?;
        if self.camera == Camera::Exterior
            && let Some(car) = t.render(openbve_formats::train::CarIndex(self.car), self.remainder)
        {
            let (center, axes) = self.route.track.follow(car.position, false)?.banked_pose();
            eye.position.0 = center.0 + axes.transform_vector(glam::DVec3::new(-7., 5., -18.));
            eye.orientation = openbve_math::Orientation64::from_direction_up(
                center.0 + axes.up * 1.5 - eye.position.0,
                axes.up,
            )
            .context("car camera")?;
        }
        eye.position.0 += eye.orientation.transform_vector(self.offset);
        if self.pan != [0.; 2] || self.roll != 0. {
            let local =
                glam::DQuat::from_euler(glam::EulerRot::YXZ, self.pan[0], self.pan[1], self.roll);
            let rot = |a| eye.orientation.transform_vector(local * a);
            eye.orientation = openbve_math::Orientation64::from_direction_up(
                rot(glam::DVec3::Z),
                rot(glam::DVec3::Y),
            )
            .context("pan camera")?;
        }
        let c = self.actual;
        let mut diagnostics = vec![
            format!(
                "{}  {:.1} KM/H  {:.1} M",
                self.label,
                t.speed() * 3.6,
                t.position()
            ),
            format!(
                "{} {:?} P{} B{} {}  TICK {}",
                if self.automatic { "AI" } else { "MAN" },
                c.direction,
                c.power,
                c.brake,
                if c.emergency { "EB" } else { "" },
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
        let [width, height] = self.extent;
        let mut view = View {
            pixels: Vec::new(),
            width,
            height,
            camera: self.camera,
            diagnostics,
        };
        view.pixels = self.display.draw(
            Viewpoint {
                wiper_speed: self.wiper_speed,
                controls: self.controls,
                ui: &self.ui,
                automatic: self.automatic,
                zoom: self.zoom,
                panel: self.plugin.as_ref().map(|p| p.panel.as_slice()),
                world: &self.world,
                id: self.id,
                eye,
                mode: self.camera,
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
        if matches!(preview, Some("departure" | "hmi")) {
            return self.departure(dump.context("missing PNG output")?, preview == Some("hmi"));
        }
        self.input(Action::ToggleAi)?;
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
        for frame in 1..=n {
            // Integer scheduling also supports display rates above the simulation rate.
            let target = u128::from(frame) * u128::from(HZ);
            while u128::from(self.world.ticks()) < target / u128::from(hz) {
                self.tick()?;
                if let Some(fault) = &self.fault {
                    anyhow::bail!("ATS failed: {fault}");
                }
            }
            self.ui.elapsed = frame as f64 / f64::from(hz);
            self.remainder = (target % u128::from(hz)) as f64 / f64::from(hz);
            let start = profile.then(std::time::Instant::now);
            let view = self.view(if preview.is_some() && frame == n {
                Output::Capture
            } else {
                Output::Readback
            })?;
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
            self.world.initialize_station(self.id, index)?
        } else {
            self.world.jump(self.id, index)?
        };
        self.display.reposition();
        self.audio.reset_announcements();
        self.actual = c;
        self.controls = c;
        self.automatic = false;
        self.remainder = 0.;
        self.camera = Camera::Cab;
        self.car = 0;
        self.anchor = self.train()?.position();
        self.zoom = 1.;
        self.pan = [0.; 2];
        self.fly_by = false;
        self.roll = 0.;
        self.offset = glam::DVec3::ZERO;
        self.ui.legacy_rain = None;
        self.ui.boarding_complete = None;
        self.ui.notice = None;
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
    pub fn preload(&mut self, window: std::sync::Arc<winit::window::Window>) -> Result<bool> {
        let t = self.world.train(self.id).context("missing train")?;
        self.display.loading(t, window)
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
            Menu::Reset => 1,
            Menu::Errors => ui.load_log.get().map_or(0, Vec::len).saturating_sub(1),
            _ => 4,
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
                (Menu::Main, 4) => return Ok(Some(crate::Next::Exit)),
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
    fn departure(&mut self, path: &std::path::Path, hmi: bool) -> Result<()> {
        use crate::safety::replay::{self, Command};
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
        self.ui.monitor = !hmi;
        let mut started = None;
        let mut lag = 0f64;
        for tick in 0..go + 130 * hz {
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
            if tick == hz {
                let frame = self.view(Output::Capture)?;
                if hmi {
                    self.audit_hmi("standstill")?;
                }
                still = Some((panel.clone(), frame));
            } else if tick > go && proof.is_none() && self.train()?.speed() >= 5. {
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
            if !hmi && tick >= go - 20 * hz && tick % 2 == 0 {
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
            !hmi && !page_ms.is_empty(),
            "train did not reach the HMI capture speed"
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
