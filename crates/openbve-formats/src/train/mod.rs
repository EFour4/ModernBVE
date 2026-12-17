//! BVE train.dat and extensions.cfg. Units are SI except where marked.
//! Source: Plugins/Train.OpenBve/Train/BVE/{TrainDatParser,ExtensionsCfgParser}.cs.
//! The consist and comment handling adapt Studio bve-core/src/traffic.rs
//! (LICENSE-Studio-MIT). Optional BveTsHacks are off.
mod dat;
mod extensions;
mod steam;
pub use steam::SteamEquipment;
mod supervision;
mod train_xml;
pub use dat::{parse_train_dat, read_train_dat};
pub use extensions::*;
pub use supervision::*;

use crate::DiagnosticWarning;
use glam::DVec3;
use std::path::Path;

fn strip_comment(s: &str) -> &str {
    s.split(';').next().unwrap_or_default().trim()
}

fn warning(path: &Path, line: usize, message: impl Into<String>) -> DiagnosticWarning {
    DiagnosticWarning {
        path: path.to_owned(),
        line,
        column: 1,
        message: message.into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrainFormat {
    Bve120,
    Bve121,
    Bve122,
    Bve200,
    Bve206,
    OpenBve(i32),
    UnknownBve(String),
    MissingHeader,
    Unsupported(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarIndex(pub usize);

#[derive(Clone, Copy, Debug, Default)]
pub struct UpDown<T> {
    pub up: T,
    pub down: T,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AccelerationCurve {
    pub a0: f64,
    pub a1: f64,
    pub v1: f64,
    pub v2: f64,
    pub exponent: f64,
}

impl AccelerationCurve {
    /// TrainManager/Power/BVE/BVEAccelerationCurve.cs before motor mass compensation.
    pub fn output(&self, speed: f64) -> f64 {
        if speed <= 0. {
            self.a0
        } else if speed < self.v1 {
            let t = speed / self.v1;
            self.a0 * (1. - t) + self.a1 * t
        } else if speed < self.v2 {
            self.v1 * self.a1 / speed
        } else {
            self.v1 * self.a1 * self.v2.powf(self.exponent - 1.) * speed.powf(-self.exponent)
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Performance {
    pub deceleration: f64,
    pub static_friction: f64,
    pub rolling_resistance: f64,
    pub drag: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Delays {
    pub power: UpDown<Vec<f64>>,
    pub brake: UpDown<Vec<f64>>,
    pub loco_brake: UpDown<Vec<f64>>,
    pub electric_brake: UpDown<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub power_jerk: UpDown<f64>,
    pub brake_jerk: UpDown<f64>,
    pub cylinder_rate: UpDown<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrakeSystem {
    #[default]
    StraightAir,
    ElectricCommand,
    AutomaticAir,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrakeControl {
    #[default]
    None,
    ClosingValve,
    DelayFilling,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Brake {
    pub system: BrakeSystem,
    pub control: BrakeControl,
    pub control_speed: f64,
    pub locomotive: Option<BrakeSystem>,
}

#[derive(Clone, Copy, Debug)]
pub struct Pressure {
    pub service: f64,
    pub emergency: f64,
    pub reservoir_min: f64,
    pub reservoir_max: f64,
    pub pipe: Option<f64>,
    operating: f64,
}
impl Pressure {
    /// Resolved brake pipe pressure after applying train.dat brake system defaults.
    pub fn operating(&self) -> f64 {
        self.operating
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HandleType {
    #[default]
    Twin,
    Single,
    InterlockedTwin,
    InterlockedReverser,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmergencyAction {
    #[default]
    None,
    PowerNeutral,
    ReverserNeutral,
    PowerAndReverserNeutral,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocoMode {
    #[default]
    Combined,
    Independent,
    Blocking,
    Unknown(i32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Handles {
    pub kind: HandleType,
    pub power: u32,
    pub brake: u32,
    pub reduce_steps: i32,
    pub emergency: EmergencyAction,
    pub loco_brake: u32,
    pub loco_mode: LocoMode,
    pub driver_power: u32,
    pub driver_brake: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Cab {
    pub car: CarIndex,
    /// Relative to the centre of the original train.dat car.
    pub position: DVec3,
}

#[derive(Clone, Copy, Debug)]
pub struct CarSpec {
    pub motor_mass: f64,
    pub motors: usize,
    pub trailer_mass: f64,
    pub trailers: usize,
    pub length: f64,
    pub front_motor: bool,
    pub width: f64,
    pub height: f64,
    pub center_of_gravity: f64,
    pub exposed_area: f64,
    pub unexposed_area: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Readhesion {
    NotFitted,
    #[default]
    A,
    B,
    C,
    D,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PassAlarm {
    #[default]
    None,
    Single,
    Loop,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DoorMode {
    #[default]
    SemiAutomatic,
    Automatic,
    Manual,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Devices {
    pub ats_sn: bool,
    pub ats_p: bool,
    pub atc: bool,
    pub eb: bool,
    pub constant_speed: bool,
    pub hold_brake: bool,
    pub readhesion: Readhesion,
    pub pass_alarm: PassAlarm,
    pub open: DoorMode,
    pub close: DoorMode,
    pub door_width_mm: f64,
    pub door_tolerance_mm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotorEntry {
    pub index: i32,
    pub pitch: f32,
    pub gain: f32,
}
impl Default for MotorEntry {
    fn default() -> Self {
        Self {
            index: -1,
            pitch: 1.,
            gain: 1.,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MotorTables {
    pub p1: Vec<MotorEntry>,
    pub p2: Vec<MotorEntry>,
    pub b1: Vec<MotorEntry>,
    pub b2: Vec<MotorEntry>,
}

#[derive(Clone, Debug)]
pub struct TrainDat {
    pub format: TrainFormat,
    pub acceleration: Vec<AccelerationCurve>,
    pub performance: Performance,
    pub delays: Delays,
    pub motion: Motion,
    pub brake: Brake,
    pub pressure: Pressure,
    pub handles: Handles,
    pub cab: Cab,
    pub car: CarSpec,
    pub devices: Devices,
    pub motor: MotorTables,
    pub warnings: Vec<DiagnosticWarning>,
}
impl TrainDat {
    pub fn motor_multiplier(&self) -> f64 {
        let c = &self.car;
        1. + c.trailers as f64 * c.trailer_mass / (c.motors as f64 * c.motor_mass)
    }
    pub fn maximum_acceleration(&self) -> f64 {
        self.acceleration
            .iter()
            .take(self.handles.power as usize)
            .map(|a| a.a0.max(a.a1))
            .fold(0., f64::max)
    }
    pub fn motor_deceleration(&self) -> f64 {
        (self.maximum_acceleration() * self.performance.deceleration).sqrt()
    }
}
