//! Deterministic BVE dynamics. Distances are metres, time seconds, speed m/s,
//! forces newtons and angles radians. Position is the front of the first car.
#![forbid(unsafe_code)]

mod auxiliary;
pub use auxiliary::SupervisionState;
pub mod brakes;
mod couplers;
mod dynamics;
mod inverter;
mod score;
mod service;
pub mod traffic;
pub mod windscreen;
mod world;

pub use dynamics::{Axle, Car, DriverMotion, Roll, Track};
pub use inverter::{Inverter, InverterPoint};
use openbve_formats::script::{Damping, ScriptRandom};
use openbve_formats::train::{CarIndex, Consist, TrainDat};
use openbve_math::TrackDistance;
pub use score::{BlackBoxEntry, ScoreEvent, ScoreKind, SessionScore, StopRecord};
pub use service::{Doors, RequestResult, StationState};
pub use world::*;

pub const HZ: u32 = 120;
pub const STEP: f64 = 1. / HZ as f64;

#[derive(Debug, thiserror::Error)]
pub enum SimError {
    #[error(transparent)]
    Format(#[from] openbve_formats::FormatError),
    #[error(transparent)]
    Track(#[from] openbve_math::TrackError),
    #[error("invalid initial state or consist dimensions")]
    InvalidTrain,
    #[error("station {0} has no usable primary-track stop marker")]
    InvalidStation(usize),
    #[error("inverter samples require nonnegative finite values and strictly increasing speeds")]
    InvalidInverter,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    Reverse,
    Neutral,
    #[default]
    Forward,
}
impl Direction {
    fn sign(self) -> f64 {
        match self {
            Self::Reverse => -1.,
            Self::Neutral => 0.,
            Self::Forward => 1.,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub direction: Direction,
    pub power: u32,
    pub brake: u32,
    /// HoldBrakeHandle is separate from service brake notches.
    pub hold: bool,
    pub emergency: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderState {
    pub position: TrackDistance,
    pub speed: f64,
    pub roll: f64,
    /// Shaking and toppling only. Re-sample cant at the interpolated axles.
    pub suspension_roll: f64,
    pub pitch: f64,
    pub doors: [f64; 2],
}

#[derive(Debug)]
pub struct Train {
    reverse_route: bool,
    has_driver_cab: bool,
    auxiliary: auxiliary::Equipment,
    dat: TrainDat,
    cars: Vec<Car>,
    length: f64,
    front: TrackDistance,
    speed: f64,
    acceleration: f64,
    driver_body: dynamics::DriverBody,
    loading_sway: Option<ScriptRandom>,
    constant_speed: bool,
    step_count: u64,
    power: brakes::NotchedHandle,
    pub doors: Doors,
    station: StationState,
    boarding_departure: f64,
    next_station: usize,
    station_rng: ScriptRandom,
    request: Option<(usize, bool)>,
    request_result: Option<RequestResult>,
    slow_pass: Option<f64>,
}

impl Train {
    pub fn new(dat: TrainDat, position: f64, speed: f64) -> Result<Self, SimError> {
        let consist = dat.consist()?;
        Self::with_consist(dat, consist, position, speed)
    }

    /// Supply an extensions.cfg consist to override axle spacing and receiver offsets.
    pub fn with_consist(
        dat: TrainDat,
        consist: Consist,
        position: f64,
        speed: f64,
    ) -> Result<Self, SimError> {
        if !position.is_finite()
            || !speed.is_finite()
            || consist.cars.is_empty()
            || !dat.motor_multiplier().is_finite()
            || consist.cars.iter().any(|c| {
                !c.mass.is_finite() || c.mass <= 0. || !c.length.is_finite() || c.length <= 0.
            })
        {
            return Err(SimError::InvalidTrain);
        }
        let mut length = 0.;
        let n = consist.cars.len();
        let mut cars = Vec::with_capacity(n);
        for (i, spec) in consist.cars.into_iter().enumerate() {
            let offset = length + 0.5 * spec.length;
            length += spec.length;
            if i + 1 < n {
                length += 0.5 * (spec.coupler.distances[0] + spec.coupler.distances[1]);
            }
            cars.push(Car::new(&dat, spec, i, offset, position, speed));
        }
        Ok(Self {
            has_driver_cab: true,
            reverse_route: false,
            auxiliary: Default::default(),
            dat,
            cars,
            length,
            front: TrackDistance(position),
            speed,
            acceleration: 0.,
            driver_body: dynamics::DriverBody::new(Damping::new(6., 0.3)?),
            loading_sway: None,
            constant_speed: false,
            step_count: 0,
            power: Default::default(),
            doors: Default::default(),
            station: StationState::Approaching,
            boarding_departure: 0.,
            next_station: 0,
            station_rng: ScriptRandom::seeded(0),
            request: None,
            request_result: None,
            slow_pass: None,
        })
    }

    /// Prescribe velocity for a controlled scenery benchmark before a fixed tick.
    /// Never used by train control or service runs.
    pub fn set_benchmark_velocity(&mut self, speed: f64) -> Result<(), SimError> {
        if !speed.is_finite() {
            return Err(SimError::InvalidTrain);
        }
        self.speed = speed;
        for car in &mut self.cars {
            car.speed = speed;
        }
        Ok(())
    }

    pub fn position(&self) -> f64 {
        self.front.0
    }
    pub fn speed(&self) -> f64 {
        self.speed
    }
    /// CabHandles.cs 262-297 limits automatic air to release, lap, service.
    pub fn set_loco_brake(&mut self, value: u32) {
        if let Some(car) = self.cars.get_mut(self.dat.cab.car.0) {
            car.brake.set_loco_brake(value);
        }
    }
    pub fn loco_brake(&self) -> u32 {
        self.cars
            .get(self.dat.cab.car.0)
            .map_or(0, |c| c.brake.loco_brake())
    }
    pub fn loco_brake_limit(&self) -> u32 {
        self.cars
            .get(self.dat.cab.car.0)
            .map_or(0, |c| c.brake.loco_brake_limit())
    }
    pub fn acceleration(&self) -> f64 {
        self.acceleration
    }
    pub fn driver_motion(&self, alpha: f64) -> DriverMotion {
        self.driver_body.sample(alpha)
    }
    /// Options.cs defaults passenger loading sway off. Use a private
    /// deterministic stream so enabling it never changes script randomness.
    pub fn configure_loading_sway(&mut self, enabled: bool) {
        self.loading_sway = enabled.then(|| ScriptRandom::seeded(0));
    }
    /// Plugin.SetHandles accepts the ATS constant-speed request only
    /// on trains fitted with the device in train.dat.
    pub fn set_constant_speed(&mut self, enabled: bool) {
        self.constant_speed = enabled && self.dat.devices.constant_speed;
    }
    pub fn constant_speed(&self) -> bool {
        self.constant_speed
    }
    /// CarBase.UpdateTopplingCantAndSpring keeps cant active when either
    /// optional part of the simulation is disabled.
    pub fn configure_roll(&mut self, toppling: bool, derailments: bool) {
        for car in &mut self.cars {
            car.enable_toppling = toppling;
            car.enable_derailments = derailments;
        }
    }
    pub fn length(&self) -> f64 {
        self.length
    }
    pub fn cars(&self) -> &[Car] {
        &self.cars
    }
    pub fn specification(&self) -> &TrainDat {
        &self.dat
    }
    /// Apply an optional VVFI envelope to every powered car.
    pub fn set_inverter(&mut self, drive: Option<Inverter>) {
        for car in self.cars.iter_mut().filter(|c| c.spec.motor) {
            car.inverter = drive.clone();
        }
    }
    /// Station.cs keeps the departure countdown even when a terminal
    /// prevents automatic departure. The clock is fixed on door opening.
    pub fn boarding_clock(&self) -> Option<(usize, f64)> {
        match self.station {
            StationState::Boarding { station, .. } => Some((station, self.boarding_departure)),
            _ => None,
        }
    }
    pub fn station(&self) -> StationState {
        self.station
    }
    pub fn shake(&mut self, car: CarIndex, impulse: f64) {
        if let Some(c) = self.cars.get_mut(car.0) {
            c.roll.impulse += impulse;
        }
    }

    /// Interpolate between the last two tick boundaries without advancing physics.
    pub fn render(&self, index: CarIndex, alpha: f64) -> Option<RenderState> {
        let car = self.cars.get(index.0)?;
        let a = car.previous;
        let b = Self::snapshot(car, &self.doors);
        let mix = |x: f64, y: f64| x + (y - x) * alpha.clamp(0., 1.);
        Some(RenderState {
            position: TrackDistance(mix(a.position.0, b.position.0)),
            speed: mix(a.speed, b.speed),
            roll: mix(a.roll, b.roll),
            suspension_roll: mix(a.suspension_roll, b.suspension_roll),
            pitch: mix(a.pitch, b.pitch),
            doors: std::array::from_fn(|i| mix(a.doors[i], b.doors[i])),
        })
    }
    fn snapshot(car: &Car, doors: &Doors) -> RenderState {
        RenderState {
            position: TrackDistance(car.center),
            speed: car.speed,
            roll: car.roll.angle(),
            suspension_roll: car.roll.shaking + car.roll.toppling,
            pitch: car.pitch.angle,
            doors: doors.fraction(),
        }
    }
    /// Single tick on uniform track. Use World for route following and traffic.
    pub fn step(&mut self, controls: Controls, track: Track) {
        for car in &mut self.cars {
            car.track = track;
        }
        self.move_cars();
        self.step_count = self.step_count.saturating_add(1);
        let controls = self.monitor(controls, controls, false);
        self.integrate(controls, self.step_count as f64 * STEP);
    }

    fn move_cars(&mut self) {
        for car in &mut self.cars {
            car.previous = Self::snapshot(car, &self.doors);
            car.center += car.speed * STEP;
        }
        self.sync_ends();
    }
    fn integrate(&mut self, mut controls: Controls, time: f64) {
        self.doors.tick();
        let requested = controls.power.min(self.dat.handles.power);
        controls.power = self.power.step(
            STEP,
            requested,
            &self.dat.delays.power,
            self.dat.handles.reduce_steps,
        );
        controls.hold &= self.dat.devices.hold_brake && controls.brake == 0 && !controls.emergency;
        if !self.doors.secured() || controls.emergency || controls.hold {
            controls.power = 0;
        }
        if controls.emergency {
            self.constant_speed = false;
        }
        let command = dynamics::ConstantSpeedCommand {
            enabled: self.constant_speed,
            time,
        };
        let n = self.cars.len();
        for (i, car) in self.cars.iter_mut().enumerate() {
            let exposed = (i == 0 && car.speed >= 0.) || (i + 1 == n && car.speed <= 0.);
            car.speed = car.update(&self.dat, controls, exposed, command);
        }
        brakes::equalize(&mut self.cars);
        if n > 1 {
            couplers::resolve(&mut self.cars);
            self.sync_ends();
        }
        for car in &mut self.cars {
            car.acceleration = (car.speed - car.previous.speed) / STEP;
            car.pitch.update(car.acceleration);
        }
        let speed = self.cars.iter().map(|c| c.speed).sum::<f64>() / n as f64;
        self.acceleration = (speed - self.speed) / STEP;
        self.speed = speed;
        if let Some(driver) = self.cars.get(self.dat.cab.car.0) {
            self.driver_body
                .update(self.acceleration, driver.speed, driver.track.axles);
        }
    }

    fn sync_ends(&mut self) {
        if let (Some(first), Some(last)) = (self.cars.first(), self.cars.last()) {
            self.front.0 = first.center + first.spec.length * 0.5;
            self.length = self.front.0 - last.center + last.spec.length * 0.5;
        }
    }
}
