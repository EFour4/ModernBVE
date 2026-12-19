//! TrainManager/Car/CarBase.cs 911–1113, 1185–1537 and Car/Axle/BVEAxle.cs.
use super::*;
use openbve_formats::script::Damping;
use openbve_formats::train::{Car as CarSpec, Readhesion};

#[derive(Clone, Copy, Debug)]
pub struct Axle {
    pub direction_y: f64,
    pub up_y: f64,
    pub adhesion: f64,
    pub density: f64,
    pub radius: f64,
    pub cant: f64,
}
impl Default for Axle {
    fn default() -> Self {
        Self {
            direction_y: 0.,
            up_y: 1.,
            adhesion: 1.,
            density: 101325. * 0.0289644 / (8.31447 * 293.15),
            radius: 0.,
            cant: 0.,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Track {
    /// Front and rear axle samples.
    pub axles: [Axle; 2],
    pub gravity: f64,
    pub gauge: f64,
    /// Optional empirical curve drag as equivalent gradient coefficient / |radius|.
    /// The BVE axle has no extra curve or tunnel drag by default.
    pub curve_coefficient: f64,
    /// Multiplier applied to aerodynamic drag in a confined bore.
    pub tunnel_drag_factor: f64,
}
impl Default for Track {
    fn default() -> Self {
        Self {
            axles: [Axle::default(); 2],
            gravity: 9.80665,
            gauge: 1.435,
            curve_coefficient: 0.,
            tunnel_drag_factor: 1.,
        }
    }
}
fn sign(x: f64) -> f64 {
    if x == 0. { 0. } else { x.signum() }
}
fn approach(x: f64, target: f64, delta: f64) -> f64 {
    if x < target {
        (x + delta).min(target)
    } else {
        (x - delta).max(target)
    }
}

/// CarBase.UpdateTopplingCantAndSpring, longitudinal suspension. The medium
/// channel in C# is tracked separately and does not feed the slow channel.
#[derive(Debug, Default)]
pub(super) struct Pitch {
    fast: f64,
    medium: f64,
    slow: f64,
    rate: f64,
    pub(super) angle: f64,
}
impl Pitch {
    pub(super) fn update(&mut self, acceleration: f64) {
        self.fast = approach(self.fast, acceleration, 1.8 * STEP);
        self.medium = approach(self.medium, self.fast, 1.2 * STEP);
        self.slow = approach(self.slow, self.fast, STEP);
        let error = 0.03 * (self.slow - self.fast).atan() - self.angle;
        self.rate = (self.rate + 3. * sign(error) * STEP).clamp(-error.abs(), error.abs());
        self.angle += self.rate * STEP;
    }
}

/// DriverBody.cs. Seat-relative angles, in radians, independent of car motion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DriverMotion {
    pub pitch: f64,
    pub roll: f64,
}

#[derive(Clone, Debug)]
pub(super) struct DriverBody {
    initial: Damping,
    pitch: Damping,
    roll: Damping,
    slow: [f64; 2],
    fast: [f64; 2],
    previous: DriverMotion,
    current: DriverMotion,
}
impl DriverBody {
    pub(super) fn new(initial: Damping) -> Self {
        Self {
            initial,
            pitch: initial,
            roll: initial,
            slow: [0.; 2],
            fast: [0.; 2],
            previous: DriverMotion::default(),
            current: DriverMotion::default(),
        }
    }
    pub(super) fn reset(&mut self) {
        *self = Self::new(self.initial);
    }
    pub(super) fn update(&mut self, acceleration: f64, speed: f64, axles: [Axle; 2]) {
        self.previous = self.current;
        // Mean signed curvature implements the harmonic-mean radius,
        // including tangent axles and opposing radii on reverse curves.
        let [front, rear] = axles.map(|a| if a.radius == 0. { 0. } else { a.radius.recip() });
        let lateral = speed * speed * (0.5 * (front + rear));
        self.slow[0] = approach(self.slow[0], lateral, STEP);
        self.fast[0] = approach(self.fast[0], lateral, 10. * STEP);
        self.slow[1] = approach(self.slow[1], acceleration, 0.25 * STEP);
        self.fast[1] = approach(self.fast[1], acceleration, 2. * STEP);
        let x = self.slow[0] - self.fast[0];
        let y = self.fast[1] - self.slow[1];
        let pitch = (0.5 * (0.1 * y * y.abs()).atan()).min(0.1);
        let roll = 0.5 * (0.3 * x * x.abs()).atan();
        self.current.pitch = self.pitch.update(STEP, pitch, true);
        self.current.roll = self.roll.update(STEP, roll, true);
    }
    pub(super) fn sample(&self, alpha: f64) -> DriverMotion {
        let mix = |a: f64, b: f64| a + (b - a) * alpha.clamp(0., 1.);
        DriverMotion {
            pitch: mix(self.previous.pitch, self.current.pitch),
            roll: mix(self.previous.roll, self.current.roll),
        }
    }
}

#[derive(Debug, Default)]
pub struct Roll {
    pub topples: bool,
    pub derailed: bool,
    pub shaking: f64,
    pub cant: f64,
    pub toppling: f64,
    pub(super) impulse: f64,
    rate: f64,
}
impl Roll {
    pub fn angle(&self) -> f64 {
        self.cant + self.shaking + self.toppling
    }
    fn update(
        &mut self,
        track: Track,
        speed: f64,
        dat: &TrainDat,
        toppling: bool,
        derailments: bool,
    ) {
        let [front, rear] = track.axles;
        let target = 0.15 * (0.03 * self.impulse).atan();
        self.impulse = approach(self.impulse, 0., (0.5 + self.impulse * self.impulse) * STEP);
        let error = target - self.shaking;
        let spring = if self.derailed {
            15.
        } else {
            1.5 * error.abs()
        };
        self.rate += sign(error) * spring * STEP;
        self.rate = approach(self.rate, 0., 0.25 * spring * STEP);
        self.shaking += self.rate * STEP;
        self.cant = ((0.5 * (front.cant.atan() + rear.cant.atan())).tan() / track.gauge).atan();
        let h = dat.car.center_of_gravity;
        let critical = std::f64::consts::FRAC_PI_2 - (2. * h / dat.car.width).atan();
        self.derailed |= derailments && self.angle().abs() > critical;
        if !toppling && !self.derailed {
            self.topples = false;
            self.toppling = 0.;
            return;
        }
        let sum = front.radius + rear.radius;
        let r = if front.radius != 0. && rear.radius != 0. {
            (front.radius * rear.radius).abs().sqrt()
        } else {
            sum.abs()
        };
        let g = track.gravity * track.gauge;
        self.topples = !self.derailed && r > 0. && r < 2. * h * speed * speed / g;
        let (target, rate) = if self.derailed {
            (
                std::f64::consts::FRAC_PI_2 * self.angle().signum(),
                self.angle().abs().max(0.1),
            )
        } else if self.topples {
            (
                -0.25 * (speed.abs() - (r * g / (2. * h)).sqrt()) * sign(sum),
                1.,
            )
        } else {
            (0., 1.)
        };
        self.toppling += (target - self.toppling).clamp(-rate, rate) * STEP;
    }
}

#[derive(Debug)]
struct Limiter {
    ceiling: f64,
    countdown: u32,
    stable: u32,
}
impl Limiter {
    // ReadhesionDevice.cs 32–104, intervals expressed as exact simulation ticks.
    fn update(&mut self, kind: Readhesion, slip: bool, target: f64) {
        let (period, apply, release, factor) = match kind {
            Readhesion::NotFitted => return,
            Readhesion::A => (120, 0., 120, 8.),
            Readhesion::B => (12, 0.9935, 480, 1.125),
            Readhesion::C => (12, 0.965, 240, 1.5),
            Readhesion::D => (6, 0.935, 36, 2.),
        };
        if self.countdown > 0 {
            self.countdown -= 1;
            return;
        }
        self.countdown = period - 1;
        if slip {
            self.ceiling = target * apply;
            self.stable = 0;
        } else {
            self.stable += period;
            if self.stable >= release {
                self.stable -= release;
                self.ceiling = if self.ceiling > target + 1. {
                    f64::INFINITY
                } else if self.ceiling < 0.025 {
                    0.025
                } else {
                    self.ceiling * factor
                };
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ConstantSpeedCommand {
    pub enabled: bool,
    pub time: f64,
}

#[derive(Default, Debug)]
struct ConstantSpeed {
    output: f64,
    next: f64,
}

impl ConstantSpeed {
    // TrainManager/Car/Systems/ConstantSpeedDevice.cs. Sample the previous
    // tick's signed acceleration *after* coupler impulses every half second.
    fn limit(&mut self, command: ConstantSpeedCommand, target: f64, acceleration: f64) -> f64 {
        if !command.enabled {
            self.output = target;
            return target;
        }
        if (command.time - self.next).abs() > 10. {
            self.next = command.time + 0.5;
        }
        if command.time >= self.next {
            self.next = command.time + 0.5;
            self.output = (self.output - 0.8 * acceleration).max(0.);
        }
        target.min(self.output).max(0.)
    }
}

#[derive(Debug)]
pub struct Car {
    source_index: openbve_formats::train::CarIndex,
    pub(super) enable_toppling: bool,
    pub(super) enable_derailments: bool,
    pub(super) inverter: Option<Inverter>,
    pub inverter_output: Option<InverterPoint>,
    pub brake: brakes::Brake,
    pub roll: Roll,
    pub(super) pitch: Pitch,
    pub motor_acceleration: f64,
    pub perceived_speed: f64,
    pub slip: [bool; 2],
    pub wheel_lock: bool,
    pub(super) spec: CarSpec,
    pub(super) offset: f64,
    pub(super) center: f64,
    pub(super) speed: f64,
    pub(super) acceleration: f64,
    constant_speed: ConstantSpeed,
    pub(super) contact: bool,
    pub(super) previous: RenderState,
    pub(super) track: Track,
    pub(super) followers: [crate::world::Follower; 2],
    limiter: Limiter,
}
impl Car {
    /// Current tracks in the same rear/front order as axle_offsets().
    pub fn axle_rails(&self) -> [openbve_formats::route::RailId; 2] {
        [self.followers[1].rail, self.followers[0].rail]
    }

    pub fn is_motor_car(&self) -> bool {
        self.spec.motor
    }

    /// Original extensions.cfg slot, stable across consist splits.
    pub fn source_index(&self) -> openbve_formats::train::CarIndex {
        self.source_index
    }
    // ReadhesionDevice.Jump and Host.ProcessJump. Keep the installed
    // equipment, air reservoirs and inverter curve across the jump.
    pub(super) fn jump(&mut self, front: f64, doors: [f64; 2]) {
        self.center = front - self.offset;
        self.speed = 0.;
        self.acceleration = 0.;
        self.contact = false;
        self.limiter.countdown = 0;
        self.limiter.ceiling = f64::INFINITY;
        self.roll = Roll::default();
        self.pitch = Pitch::default();
        self.brake.reset_hold();
        self.motor_acceleration = 0.;
        self.inverter_output = None;
        self.perceived_speed = 0.;
        self.slip = [false; 2];
        self.wheel_lock = false;
        self.previous = RenderState {
            position: TrackDistance(front - self.offset),
            doors,
            ..Default::default()
        };
    }
    /// Rear and front axle offsets from car center, in metres.
    pub fn axle_offsets(&self) -> [f64; 2] {
        self.spec.body.axles
    }
    pub(super) fn new(
        dat: &TrainDat,
        spec: CarSpec,
        i: usize,
        offset: f64,
        front: f64,
        speed: f64,
    ) -> Self {
        Self {
            source_index: openbve_formats::train::CarIndex(i),
            brake: brakes::Brake::for_car(dat, spec.motor, i == dat.cab.car.0),
            enable_toppling: true,
            enable_derailments: true,
            inverter: None,
            inverter_output: None,
            roll: Roll::default(),
            pitch: Pitch::default(),
            motor_acceleration: 0.,
            perceived_speed: speed,
            slip: [false; 2],
            wheel_lock: false,
            spec,
            offset,
            center: front - offset,
            speed,
            acceleration: 0.,
            constant_speed: ConstantSpeed::default(),
            contact: false,
            previous: RenderState {
                position: TrackDistance(front - offset),
                speed,
                ..Default::default()
            },
            track: Track::default(),
            followers: Default::default(),
            limiter: Limiter {
                ceiling: f64::INFINITY,
                countdown: 0,
                stable: 0,
            },
        }
    }
    pub fn mass(&self) -> f64 {
        self.spec.mass
    }
    /// Motor effort along the reverser direction. Negative for electric braking.
    pub fn tractive_effort(&self) -> f64 {
        self.spec.mass * self.motor_acceleration
    }
    pub fn track(&self) -> Track {
        self.track
    }

    fn resistance(&self, dat: &TrainDat, speed: f64, exposed: bool) -> f64 {
        let mut area = if exposed {
            dat.car.exposed_area
        } else {
            dat.car.unexposed_area
        };
        if area == 0. {
            area = 5.616;
        }
        let track = self.track;
        let p = &dat.performance;
        let [a, b] = track.axles.map(|axle| {
            let drag = area * p.drag * axle.density / (2. * self.mass().max(1.));
            let curve = if axle.radius == 0. {
                0.
            } else {
                track.curve_coefficient / axle.radius.abs()
            };
            track.gravity * (p.rolling_resistance + curve)
                + drag * speed * speed * track.tunnel_drag_factor
        });
        0.5 * (a + b)
    }

    // BVEMotorCar.TargetAcceleration and the BVE notch curves (constant torque,
    // constant power and high-speed power falloff). Motor audio follows perceived speed.
    fn traction(
        &mut self,
        dat: &TrainDat,
        c: Controls,
        speed: f64,
        limits: [f64; 2],
        motor_brake: f64,
        command: ConstantSpeedCommand,
    ) -> f64 {
        let direction = c.direction.sign();
        let powered =
            self.spec.motor && direction != 0. && c.power > 0 && !c.emergency && motor_brake == 0.;
        let mut spin = 0.;
        let mut target = 0.;
        self.slip = [false; 2];
        self.inverter_output = None;
        if powered && let Some(curve) = dat.acceleration.get(c.power as usize - 1) {
            target = (curve.output(direction * speed) * dat.motor_multiplier())
                .min(self.limiter.ceiling);
            if let Some(inverter) = &self.inverter {
                let output = inverter.sample(self.perceived_speed);
                target = target.min(output.effort / self.mass());
                self.inverter_output = Some(output);
            }
            self.slip = limits.map(|limit| target >= limit);
            for slips in self.slip {
                if slips {
                    spin += direction * target * self.mass();
                }
            }
        }
        if self.spec.motor {
            self.limiter
                .update(dat.devices.readhesion, self.slip.contains(&true), target);
        }
        if powered {
            target = self
                .constant_speed
                .limit(command, target, self.acceleration * direction);
        }
        if spin != 0. {
            target = 0.;
        }
        if self.spec.motor && motor_brake != 0. {
            target = -motor_brake;
        }
        let a = self.motor_acceleration;
        let motion = &dat.motion;
        let jerk = if a < target {
            if a < 0. {
                motion.brake_jerk.down
            } else {
                motion.power_jerk.up
            }
        } else if a > 0. || target >= 0. {
            motion.power_jerk.down
        } else {
            motion.brake_jerk.up
        };
        self.motor_acceleration = if direction == 0. || self.roll.derailed {
            0.
        } else {
            approach(a, target, if jerk > 0. { jerk } else { 10. } * STEP)
        };
        spin
    }

    pub(super) fn update(
        &mut self,
        dat: &TrainDat,
        c: Controls,
        exposed: bool,
        command: ConstantSpeedCommand,
    ) -> f64 {
        let speed = self.speed;
        let track = self.track;
        let g = track.gravity;
        let mut brake = self.brake.step(
            STEP,
            speed,
            c.brake,
            c.emergency,
            c.direction != Direction::Neutral,
        );
        self.brake.apply_hold(
            &mut brake,
            c.hold,
            command.time,
            self.acceleration,
            self.perceived_speed,
        );
        let mut drive = -0.5 * (track.axles[0].direction_y + track.axles[1].direction_y) * g;
        let mut friction = self.resistance(dat, speed, exposed);
        let limits = track.axles.map(|a| {
            if self.roll.derailed {
                0.
            } else {
                dat.performance.static_friction * a.adhesion * (a.up_y * g)
            }
        });
        let spin = self.traction(dat, c, speed, limits, brake.motor, command);
        self.wheel_lock = self.roll.derailed;
        if self.roll.derailed {
            friction += 0.5 * g;
        } else if spin == 0. {
            let pneumatic = if speed.abs() <= 0.01 && drive != 0. {
                brake.pneumatic.min(drive.abs())
            } else {
                brake.pneumatic
            };
            for limit in limits {
                if pneumatic >= limit {
                    self.wheel_lock = true;
                } else {
                    friction += 0.5 * pneumatic;
                }
            }
        }
        if self.motor_acceleration > 0. {
            drive += c.direction.sign() * self.motor_acceleration;
        } else if c.direction != Direction::Neutral {
            for (i, limit) in limits.into_iter().enumerate() {
                if -self.motor_acceleration >= limit {
                    self.slip[i] = true;
                } else {
                    friction -= 0.5 * self.motor_acceleration;
                }
            }
        }
        let target = if self.wheel_lock {
            0.
        } else {
            speed + spin / 2500.
        };
        let diff = target - self.perceived_speed;
        let mut rate = if diff < 0. { 5. } else { 1. } * g * STEP;
        rate *= 1. - 0.7 / (diff * diff + 1.);
        rate *= 1. - rate * rate / (rate * rate + 1000.);
        self.perceived_speed = approach(self.perceived_speed, target, rate);
        let next = if drive.abs() < friction {
            approach(speed, 0., (friction - drive * sign(speed)) * STEP)
        } else {
            speed + (drive - friction * sign(speed)) * STEP
        };
        self.roll.update(
            track,
            next,
            dat,
            self.enable_toppling,
            self.enable_derailments,
        );
        next
    }
}

#[test]
fn driver_body_matches_compiled_csharp_trace() -> Result<(), SimError> {
    // TrainManager/Train/DriverBody.cs and OpenBveApi/Objects/Damping.cs
    // compiled unchanged. Sample every 30 updates at 120 Hz. At one second
    // change from traction to braking and reverse the front axle curvature.
    let expected = [
        (0.0004693376712967766, -0.0013713135869603725),
        (0.009897175054940217, -0.010922540429330652),
        (0.03634254723801218, -0.0037448991338696618),
        (0.04381845176420112, 0.003729317840271766),
        (0.02591030427060573, 0.01295488087784848),
        (-0.00037586797173517887, 0.08601407110922576),
        (-0.010535531897173373, 0.06725740116518529),
        (-0.017419015595863823, -0.0041627911550302064),
    ];
    let mut body = DriverBody::new(Damping::new(6., 0.3)?);
    for (i, (pitch, roll)) in expected.into_iter().enumerate() {
        let a = if i < 4 { 1. } else { -1. };
        let mut axles = [Axle::default(); 2];
        axles[0].radius = 100. * a;
        for _ in 0..30 {
            body.update(a, 10., axles);
        }
        let current = body.sample(1.);
        assert!((current.pitch - pitch).abs() < 1e-12);
        assert!((current.roll - roll).abs() < 1e-12);
    }
    body.reset();
    assert_eq!(body.sample(0.5), DriverMotion::default());
    Ok(())
}
