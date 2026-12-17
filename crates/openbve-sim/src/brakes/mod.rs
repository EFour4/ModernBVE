//! TrainManager's BVE brake equipment. Pressures are in Pa, rates in Pa/s,
//! handle delays in seconds and decelerations in m/s².

mod pneumatic;
#[cfg(test)]
mod tests;

use openbve_formats::train::{BrakeControl, BrakeSystem, LocoMode, Pressure, TrainDat, UpDown};
use std::collections::VecDeque;

/// PowerHandle and BrakeHandle share a FIFO. Only the first change walks a
/// single notch. New requests behind a pending change queue the target itself.
#[derive(Clone, Debug, Default)]
pub struct NotchedHandle {
    actual: u32,
    time: f64,
    pending: VecDeque<(f64, u32)>,
}

impl NotchedHandle {
    /// The caller limits requests to the available notches. Set reduce_steps
    /// to one for brakes, or use the train.dat power reduction setting.
    pub fn step(
        &mut self,
        dt: f64,
        requested: u32,
        delays: &UpDown<Vec<f64>>,
        reduce_steps: i32,
    ) -> u32 {
        let last = self.pending.back().map_or(self.actual, |&(_, n)| n);
        if requested != last {
            let increasing = requested > last;
            let next = if !self.pending.is_empty() {
                requested
            } else if increasing {
                self.actual + 1
            } else if reduce_steps <= 1 {
                self.actual - 1
            } else if requested == 0 || self.actual - requested >= reduce_steps as u32 {
                requested
            } else {
                self.actual
            };
            if next != last {
                let table = if increasing { &delays.up } else { &delays.down };
                let delay = table
                    .get(self.actual as usize)
                    .or_else(|| table.last())
                    .copied()
                    .unwrap_or_default();
                self.pending.push_back((self.time + delay, next));
            }
        }
        if let Some((_, n)) = self.pending.pop_front_if(|(due, _)| *due <= self.time) {
            self.actual = n;
        }
        self.time += dt;
        self.actual
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pressures {
    pub main: f64,
    pub equalizing: f64,
    pub pipe: f64,
    pub auxiliary: f64,
    pub cylinder: f64,
    pub straight: f64,
}

/// Nonnegative magnitudes before adhesion limits and motor jerk.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BrakeOutput {
    pub pneumatic: f64,
    pub motor: f64,
}

#[derive(Clone, Debug, Default)]
struct HoldBrake {
    output: f64,
    next: f64,
}

#[derive(Clone, Debug, Default)]
struct Regeneration {
    delay: UpDown<f64>,
    maximum: f64,
    last_notch: u32,
    remaining: f64,
    last_output: f64,
}

impl Regeneration {
    // ElectricCommandBrake.CurrentMotorDeceleration and the identical
    // ElectromagneticStraightAirBrake method keep the previous output during
    // the timer, but cut it immediately when the handle is released.
    fn update(&mut self, dt: f64, notch: u32, fraction: f64) -> f64 {
        if self.last_notch != notch {
            self.remaining = if notch > self.last_notch {
                self.delay.up
            } else {
                self.delay.down
            };
            self.last_notch = notch;
        }
        if notch == 0 {
            return 0.;
        }
        self.remaining -= dt;
        if self.remaining < 0. {
            self.last_output = fraction * self.maximum;
        }
        self.last_output
    }
}

#[derive(Clone, Debug)]
struct Locomotive {
    driver: u32,
    limit: u32,
    mode: LocoMode,
    actual: NotchedHandle,
    delays: UpDown<Vec<f64>>,
}

#[derive(Clone, Copy)]
struct Demand {
    notch: u32,
    fraction: f64,
}

#[derive(Clone, Debug)]
pub struct Brake {
    system: BrakeSystem,
    train_air: bool,
    locomotive: Option<Locomotive>,
    control: BrakeControl,
    control_speed: f64,
    max_notch: u32,
    handle: NotchedHandle,
    delays: UpDown<Vec<f64>>,
    air_pending: Option<u32>,
    motor_car: bool,
    main_equipment: bool,
    regen: Regeneration,
    hold: HoldBrake,
    service_deceleration: f64,
    limits: Pressure,
    cylinder_rate: UpDown<f64>,
    pipe_coefficient: f64,
    cylinder_coefficient: f64,
    compressor: bool,
    p: Pressures,
}

impl Brake {
    /// A charged, released motor or trailer car. Use for_car for a driving trailer.
    pub fn new(dat: &TrainDat, motor: bool) -> Self {
        Self::for_car(dat, motor, false)
    }

    /// TrainDatParser.cs 1298–1330. Pin the normally randomized main
    /// reservoir at its upper working pressure for deterministic replay.
    pub fn for_car(dat: &TrainDat, motor: bool, driver: bool) -> Self {
        let system = dat.brake.system;
        // TrainDatParser.cs 1258-1298 replaces only the driver's equipment,
        // retaining the train-wide pipe and ordinary handle parameters.
        let local = dat.brake.locomotive.filter(|_| driver);
        let cars = dat.car.motors.saturating_add(dat.car.trailers).max(1);
        let pipe = dat.pressure.operating();
        Self {
            system: local.unwrap_or(system),
            train_air: system == BrakeSystem::AutomaticAir,
            locomotive: local.map(|equipment| Locomotive {
                driver: 0,
                limit: if equipment == BrakeSystem::AutomaticAir {
                    2
                } else {
                    dat.handles.loco_brake
                },
                mode: dat.handles.loco_mode,
                actual: NotchedHandle::default(),
                delays: dat.delays.loco_brake.clone(),
            }),
            control: dat.brake.control,
            control_speed: dat.brake.control_speed,
            max_notch: if system == BrakeSystem::AutomaticAir {
                2
            } else {
                dat.handles.brake.max(1)
            },
            handle: NotchedHandle::default(),
            delays: dat.delays.brake.clone(),
            air_pending: None,
            motor_car: motor,
            main_equipment: motor || driver || system == BrakeSystem::ElectricCommand,
            regen: Regeneration {
                delay: dat.delays.electric_brake,
                maximum: dat.motor_deceleration(),
                ..Regeneration::default()
            },
            hold: HoldBrake::default(),
            service_deceleration: dat.performance.deceleration,
            limits: dat.pressure,
            cylinder_rate: dat.motion.cylinder_rate,
            pipe_coefficient: if system == BrakeSystem::AutomaticAir {
                0.25
            } else {
                0.075
            } / cars as f64,
            cylinder_coefficient: (200_000. / dat.pressure.emergency - 1.).clamp(0.1, 1.),
            compressor: false,
            p: Pressures {
                main: dat.pressure.reservoir_max,
                equalizing: 1.005 * pipe,
                pipe,
                auxiliary: 0.975 * pipe,
                ..Pressures::default()
            },
        }
    }

    pub fn pressures(&self) -> Pressures {
        self.p
    }

    pub fn actual_notch(&self) -> u32 {
        self.handle.actual
    }

    pub(super) fn reset_hold(&mut self) {
        self.hold = HoldBrake::default();
    }

    /// Train/BrakeSystem.cs:223 and Car/Systems/HoldBrake.cs. This feedback
    /// replaces zero motor demand even below the normal regeneration cut-off.
    /// Disabling it clears output but preserves the half-second sample clock.
    pub(super) fn apply_hold(
        &mut self,
        output: &mut BrakeOutput,
        enabled: bool,
        time: f64,
        acceleration: f64,
        perceived_speed: f64,
    ) {
        if !enabled || output.motor != 0. {
            self.hold.output = 0.;
            return;
        }
        if time >= self.hold.next {
            self.hold.next = time + 0.5;
            if perceived_speed != 0. {
                self.hold.output += 0.8 * acceleration * perceived_speed.signum();
            }
            self.hold.output = self.hold.output.max(0.).min(self.regen.maximum);
        }
        output.motor = self.hold.output;
    }

    pub(super) fn set_loco_brake(&mut self, value: u32) {
        if let Some(loco) = &mut self.locomotive {
            // Both Handles.LocoBrake.ApplyState overloads set Actual when
            // the driver moves the handle, ahead of the next safety update.
            loco.driver = value.min(loco.limit);
            loco.actual.actual = loco.driver;
        }
    }

    pub(super) fn loco_brake(&self) -> u32 {
        self.locomotive.as_ref().map_or(0, |l| l.driver)
    }

    pub(super) fn loco_brake_limit(&self) -> u32 {
        self.locomotive.as_ref().map_or(0, |l| l.limit)
    }

    fn demands(&mut self, dt: f64, train: Demand, emergency: bool) -> (Demand, Demand) {
        let Some(loco) = &mut self.locomotive else {
            return (train, train);
        };
        let air = self.system == BrakeSystem::AutomaticAir;
        let notch = if air {
            loco.driver
        } else {
            let requested = if emergency { loco.limit } else { loco.driver };
            loco.actual.step(dt, requested, &loco.delays, 1)
        };
        let local = Demand {
            notch,
            fraction: f64::from(notch) / f64::from(loco.limit.max(1)),
        };
        // Train/BrakeSystem.cs 100-216. Mixed handles compare the
        // normalized cylinder pressure to the notched target in Pa, as
        // upstream does. Motor demand uses a separate selector.
        let use_local = match loco.mode {
            LocoMode::Independent => true,
            LocoMode::Blocking => notch != 0,
            LocoMode::Combined if air == self.train_air => local.fraction >= train.fraction,
            LocoMode::Combined => {
                let target = if air { train.fraction } else { local.fraction };
                self.p.cylinder / self.limits.service >= self.limits.service * target
            }
            LocoMode::Unknown(_) => false,
        };
        (
            if use_local { local } else { train },
            if notch != 0 { local } else { train },
        )
    }

    /// Advance handle then equipment. Automatic air uses release=0, lap=1,
    /// service=2. Emergency venting is independent of handle delays.
    pub fn step(
        &mut self,
        dt: f64,
        speed: f64,
        notch: u32,
        emergency: bool,
        reverser_engaged: bool,
    ) -> BrakeOutput {
        let requested = if emergency {
            self.max_notch
        } else {
            notch.min(self.max_notch)
        };
        let actual = if self.train_air {
            // Handles.AirBrake.cs queues release/service for the next
            // update and applies lap immediately.
            if let Some(next) = self.air_pending.take() {
                self.handle.actual = next;
            } else if requested == 1 {
                self.handle.actual = requested;
            } else if requested != self.handle.actual {
                self.air_pending = Some(requested);
            }
            self.handle.actual
        } else {
            self.handle.step(dt, requested, &self.delays, 1)
        };
        self.step_actual(dt, speed, actual, emergency, reverser_engaged)
    }

    /// Drive equipment directly from an externally timed actual handle.
    pub fn step_actual(
        &mut self,
        dt: f64,
        speed: f64,
        notch: u32,
        emergency: bool,
        reverser_engaged: bool,
    ) -> BrakeOutput {
        let notch = notch.min(self.max_notch);
        let fraction = f64::from(notch) / f64::from(self.max_notch);
        let (air, motor) = self.demands(dt, Demand { notch, fraction }, emergency);
        let enabled = self.motor_car
            && reverser_engaged
            && !emergency
            && self.system != BrakeSystem::AutomaticAir;
        self.pneumatics(
            dt,
            air.notch,
            air.fraction,
            emergency,
            enabled && speed.abs() > self.control_speed,
        );
        BrakeOutput {
            pneumatic: self.p.cylinder / self.limits.service * self.service_deceleration,
            motor: if enabled && speed.abs() >= self.control_speed {
                self.regen.update(dt, motor.notch, motor.fraction)
            } else {
                0.
            },
        }
    }
}

/// Train/BrakeSystem.cs legacy pressure distribution for a train.dat consist.
/// Call after all cars have completed the same tick.
pub fn equalize(cars: &mut [crate::Car]) {
    if cars.len() > 1 {
        let pressure = cars.iter().map(|car| car.brake.p.pipe).sum::<f64>() / cars.len() as f64;
        for car in cars {
            car.brake.p.pipe = pressure;
        }
    }
}
