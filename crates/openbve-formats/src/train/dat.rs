use super::*;
use crate::{
    FormatError,
    encoding::{TextEncoding, read_text},
    numeric::number,
};

// Preserve the simulator's rounded coefficient, not a fresh division by 3.6.
const KMH: f64 = 0.277777777777778;

pub fn read_train_dat(
    path: &Path,
    encoding: Option<TextEncoding>,
) -> Result<TrainDat, FormatError> {
    parse(path, &read_text(path, encoding)?.text)
}
pub fn parse_train_dat(text: &str) -> Result<TrainDat, FormatError> {
    parse(Path::new("train.dat"), text)
}

fn header(line: &str) -> TrainFormat {
    match line.to_ascii_lowercase().as_str() {
        "bve1200000" => TrainFormat::Bve120,
        "bve1210000" => TrainFormat::Bve121,
        "bve1220000" => TrainFormat::Bve122,
        "bve2000000" => TrainFormat::Bve200,
        "bve2060000" => TrainFormat::Bve206,
        "openbve" => TrainFormat::OpenBve(0),
        s if s.starts_with("openbve") => {
            TrainFormat::OpenBve(number(&s[7..]).and_then(integer).unwrap_or(-1))
        }
        s if s.starts_with("bve") => TrainFormat::UnknownBve(line.into()),
        "#acceleration" | "#deceleration" | "#delay" | "#move" | "#brake" | "#pressure"
        | "#handle" | "#cab" | "#car" | "#device" | "motor_p1" | "motor_p2" | "brake_p1"
        | "brake_p2" => TrainFormat::MissingHeader,
        _ => TrainFormat::Unsupported(line.into()),
    }
}

fn integer(x: f64) -> Option<i32> {
    (i32::MIN as f64..=i32::MAX as f64)
        .contains(&x)
        .then_some(x.round_ties_even() as i32)
}

impl TrainDat {
    fn new(format: TrainFormat) -> Self {
        let jerk = UpDown { up: 10., down: 10. };
        let table = || vec![MotorEntry::default(); 16];
        Self {
            format,
            acceleration: vec![],
            performance: Performance {
                deceleration: KMH,
                static_friction: 0.35,
                rolling_resistance: 0.0025,
                drag: 1.1,
            },
            delays: Delays::default(),
            motion: Motion {
                power_jerk: jerk,
                brake_jerk: jerk,
                cylinder_rate: UpDown {
                    up: 300000.,
                    down: 200000.,
                },
            },
            brake: Brake::default(),
            pressure: Pressure {
                service: 440000.,
                emergency: 440000.,
                reservoir_min: 690000.,
                reservoir_max: 780000.,
                pipe: None,
                operating: 0.,
            },
            handles: Handles {
                power: 8,
                brake: 8,
                ..Handles::default()
            },
            cab: Cab {
                car: CarIndex(0),
                position: DVec3::ZERO,
            },
            car: CarSpec {
                motor_mass: 1.,
                motors: 1,
                trailer_mass: 1.,
                trailers: 0,
                length: 20.,
                front_motor: true,
                width: 2.6,
                height: 3.6,
                center_of_gravity: 1.6,
                exposed_area: 0.65 * 2.6 * 3.6,
                unexposed_area: 0.2 * 2.6 * 3.6,
            },
            devices: Devices {
                door_width_mm: 1000.,
                ..Devices::default()
            },
            motor: MotorTables {
                p1: table(),
                p2: table(),
                b1: table(),
                b2: table(),
            },
            warnings: vec![],
        }
    }

    fn delay(&mut self, row: usize, line: &str, value: f64) -> bool {
        let version = match self.format {
            TrainFormat::OpenBve(v) => Some(v),
            _ => None,
        };
        let array = || {
            if version >= Some(1534) {
                line.split(',')
                    .map(|v| number(v).unwrap_or_default())
                    .collect()
            } else {
                vec![value]
            }
        };
        let d = &mut self.delays;
        match row {
            0 => d.power.up = array(),
            1 => d.power.down = array(),
            2 => d.brake.up = array(),
            3 => d.brake.down = array(),
            4 if version >= Some(1830) => d.electric_brake.up = value,
            5 if version >= Some(1830) => d.electric_brake.down = value,
            4 | 6 if version.is_some() => d.loco_brake.up = array(),
            5 | 7 if version.is_some() => d.loco_brake.down = array(),
            4 | 6 => d.electric_brake.up = value,
            5 | 7 => d.electric_brake.down = value,
            _ => return false,
        }
        true
    }

    fn acceleration_row(&mut self, path: &Path, lineno: usize, row: usize, line: &str) {
        let mut c = AccelerationCurve::default();
        let mut bad = false;
        for (i, field) in line.split(',').enumerate() {
            let Some(x) = number(field).filter(|n| *n > 0.) else {
                bad = true;
                continue;
            };
            match i {
                0 => c.a0 = x * KMH,
                1 => c.a1 = x * KMH,
                2 => c.v1 = x * KMH,
                3 => {
                    c.v2 = x * KMH;
                    if c.v2 < c.v1 {
                        bad = true;
                        c.v2 = c.v1;
                    }
                }
                4 => {
                    let legacy = matches!(
                        self.format,
                        TrainFormat::Bve120 | TrainFormat::Bve121 | TrainFormat::Bve122
                    );
                    c.exponent = if legacy {
                        (1. - x.ln() * c.v2 * 4.439346232277577).min(4.)
                    } else {
                        x
                    };
                    if c.exponent <= 0. {
                        bad = true;
                        c.exponent = 1.;
                    }
                }
                _ => bad = true,
            }
        }
        if bad {
            self.warnings.push(warning(
                path,
                lineno,
                format!("Invalid acceleration data: {line}"),
            ));
        }
        self.acceleration.truncate(row);
        self.acceleration.push(c);
    }

    fn handle(&mut self, row: usize, x: i32) -> bool {
        let h = &mut self.handles;
        let notches = if x > 0 { x as u32 } else { 8 };
        let driver = matches!(self.format, TrainFormat::OpenBve(15311..));
        match row {
            0 => {
                h.kind = match x {
                    0 => HandleType::Twin,
                    1 => HandleType::Single,
                    2 => HandleType::InterlockedTwin,
                    3 => HandleType::InterlockedReverser,
                    _ => {
                        h.kind = HandleType::Twin;
                        return false;
                    }
                }
            }
            1 => {
                h.power = notches;
                return x > 0;
            }
            2 => {
                h.brake = notches;
                return x > 0 || self.brake.system == BrakeSystem::AutomaticAir;
            }
            3 => h.reduce_steps = if x == -1 { 0 } else { x },
            4 => {
                h.emergency = match x {
                    0 => EmergencyAction::None,
                    1 => EmergencyAction::PowerNeutral,
                    2 => EmergencyAction::ReverserNeutral,
                    3 => EmergencyAction::PowerAndReverserNeutral,
                    _ => return false,
                }
            }
            5 => {
                h.loco_brake = if x >= 0 { x as u32 } else { 8 };
                return x >= 0;
            }
            6 => {
                h.loco_mode = match x {
                    0 => LocoMode::Combined,
                    1 => LocoMode::Independent,
                    2 => LocoMode::Blocking,
                    _ => LocoMode::Unknown(x),
                }
            }
            7 if driver => {
                h.driver_power = notches;
                return x > 0;
            }
            8 if driver => {
                h.driver_brake = notches;
                return x > 0;
            }
            _ => return false,
        }
        true
    }

    fn scalar(&mut self, section: &str, row: usize, line: &str) -> bool {
        let Some(x) = number(line) else { return false };
        let i = x.round_ties_even() as i32;
        let c = &mut self.car;
        let d = &mut self.devices;
        match (section, row) {
            ("#performance" | "#deceleration", r) if x >= 0. => match r {
                0 => self.performance.deceleration = x * KMH,
                1 => self.performance.static_friction = x,
                3 => self.performance.rolling_resistance = x,
                4 => self.performance.drag = x,
                _ => return false,
            },
            ("#delay", r) => return self.delay(r, line, x),
            ("#move", 0) if x != 0. => self.motion.power_jerk.up = 0.01 * x,
            ("#move", 1) if x != 0. => self.motion.power_jerk.down = 0.01 * x,
            ("#move", 2) if x != 0. => self.motion.brake_jerk.up = 0.01 * x,
            ("#move", 3) if x != 0. => self.motion.brake_jerk.down = 0.01 * x,
            ("#move", 4) if x >= 0. => self.motion.cylinder_rate.up = 1000. * x,
            ("#move", 5) if x >= 0. => self.motion.cylinder_rate.down = 1000. * x,
            ("#brake", 0) => {
                self.brake.system = match i {
                    0 => BrakeSystem::StraightAir,
                    1 => BrakeSystem::ElectricCommand,
                    2 => BrakeSystem::AutomaticAir,
                    _ => {
                        self.brake.system = BrakeSystem::StraightAir;
                        return false;
                    }
                }
            }
            ("#brake", 1) => {
                self.brake.control = match i {
                    0 => BrakeControl::None,
                    1 => BrakeControl::ClosingValve,
                    2 => BrakeControl::DelayFilling,
                    _ => {
                        self.brake.control = BrakeControl::None;
                        return false;
                    }
                }
            }
            ("#brake", 2)
                if x >= 0. && (x == 0. || self.brake.system != BrakeSystem::AutomaticAir) =>
            {
                self.brake.control_speed = x * KMH
            }
            ("#brake", 3) => match i {
                0 => {}
                1 => self.brake.locomotive = Some(BrakeSystem::StraightAir),
                2 => self.brake.locomotive = Some(BrakeSystem::AutomaticAir),
                _ => return false,
            },
            ("#pressure", r) if x > 0. => match r {
                0 => self.pressure.service = x * 1000.,
                1 => self.pressure.emergency = x * 1000.,
                2 => self.pressure.reservoir_min = x * 1000.,
                3 => self.pressure.reservoir_max = x * 1000.,
                4 => self.pressure.pipe = Some(x * 1000.),
                _ => return false,
            },
            ("#handle", r) => return integer(x).is_some_and(|n| self.handle(r, n)),
            ("#cab" | "#cockpit", r @ 0..=2) => self.cab.position[r] = 0.001 * x,
            ("#cab" | "#cockpit", 3) => self.cab.car = CarIndex(i as usize),
            ("#car", 0) if x > 0. => c.motor_mass = x * 1000.,
            ("#car", 1) if x > 0. => c.motors = (x.round_ties_even() as usize).max(1),
            ("#car", 2) => c.trailer_mass = x * 1000.,
            ("#car", 3) if x >= 0. => c.trailers = x.round_ties_even() as usize,
            ("#car", 4) if x > 0. => c.length = x,
            ("#car", 5) => c.front_motor = x == 1.,
            ("#car", r @ (6 | 7)) if x > 0. => {
                if r == 6 {
                    c.width = x;
                } else {
                    c.height = x;
                }
                c.exposed_area = 0.65 * c.width * c.height;
                c.unexposed_area = 0.2 * c.width * c.height;
            }
            ("#car", 8) => c.center_of_gravity = x,
            ("#car", 9) if x > 0. => {
                c.exposed_area = x;
                c.unexposed_area = 0.2 * c.width * c.height;
            }
            ("#car", 10) if x > 0. => c.unexposed_area = x,
            ("#device", 0) => {
                d.ats_sn |= x == 0. || x == 1.;
                d.ats_p |= x == 1.;
            }
            ("#device", 1) => d.atc |= x == 1. || x == 2.,
            ("#device", 2) => d.eb |= x == 1.,
            ("#device", 3) => d.constant_speed = x == 1.,
            ("#device", 4) => d.hold_brake = x == 1.,
            ("#device", 5) => {
                d.readhesion = match i {
                    0 => Readhesion::A,
                    1 => Readhesion::B,
                    2 => Readhesion::C,
                    3 => Readhesion::D,
                    _ => {
                        d.readhesion = Readhesion::NotFitted;
                        return false;
                    }
                }
            }
            ("#device", 7) => {
                d.pass_alarm = match i {
                    0 => PassAlarm::None,
                    1 => PassAlarm::Single,
                    2 => PassAlarm::Loop,
                    _ => return false,
                }
            }
            ("#device", r @ (8 | 9)) => {
                let mode = match i {
                    0 => DoorMode::SemiAutomatic,
                    1 => DoorMode::Automatic,
                    2 => DoorMode::Manual,
                    _ => return false,
                };
                if r == 8 {
                    d.open = mode;
                } else {
                    d.close = mode;
                }
            }
            ("#device", 10) if x >= 0. => d.door_width_mm = x,
            ("#device", 11) if x >= 0. => d.door_tolerance_mm = x,
            _ => return false,
        }
        true
    }

    fn finish(&mut self, path: &Path) -> Result<(), FormatError> {
        let c = &mut self.car;
        let count = c.count()?;
        if c.trailers > 0 && c.trailer_mass <= 0. {
            c.trailer_mass = 1.;
            self.warnings
                .push(warning(path, 1, "Non-positive trailer mass, using 1 kg"));
        }
        if self.cab.car.0 >= count {
            self.cab.car = CarIndex(0);
            self.warnings.push(warning(
                path,
                1,
                "Driver car outside consist, using first car",
            ));
        }
        self.cab.position.z += 0.5 * c.length;
        let h = &mut self.handles;
        if h.driver_power == 0 {
            h.driver_power = h.power;
        }
        if h.driver_brake == 0 {
            h.driver_brake = h.brake;
        }
        let air = self.brake.system == BrakeSystem::AutomaticAir;
        if self.brake.locomotive == Some(BrakeSystem::AutomaticAir) {
            h.loco_brake = 3;
        }
        if air {
            h.brake = 3;
            h.driver_brake = 3;
            h.kind = HandleType::Twin;
        }
        // TrainDatParser applies the hold notch adjustment before disabling hold on air brakes.
        if self.devices.hold_brake && h.brake > 1 {
            h.brake -= 1;
        }
        if air {
            self.devices.hold_brake = false;
        }
        let p = &mut self.pressure;
        let nominal = p.emergency + 0.75 * (p.reservoir_min - p.emergency);
        p.operating = p.pipe.unwrap_or(if air {
            nominal.min(p.reservoir_min)
        } else if p.emergency < 480000. && p.reservoir_min > 500000. {
            490000.
        } else {
            nominal
        });
        if self.acceleration.len() != h.power as usize {
            self.warnings.push(warning(
                path,
                1,
                "Acceleration curve count differs from power notches",
            ));
        }
        for (i, c) in self
            .acceleration
            .iter_mut()
            .take(h.power as usize)
            .enumerate()
        {
            let mut repaired = false;
            for v in [&mut c.a0, &mut c.a1, &mut c.v1, &mut c.v2, &mut c.exponent] {
                if *v <= 0. {
                    *v = 1.;
                    repaired = true;
                }
            }
            if c.v1 > c.v2 {
                c.v1 = 0.5 * (c.v1 + c.v2);
                c.v2 = c.v1;
                repaired = true;
            }
            if repaired {
                self.warnings.push(warning(
                    path,
                    1,
                    format!("Repaired invalid acceleration entry {}", i + 1),
                ));
            }
        }
        Ok(())
    }
}

fn motor_row(table: &mut Vec<MotorEntry>, row: usize, line: &str) -> bool {
    let mut e = table.get(row).copied().unwrap_or_default();
    let mut valid = true;
    for (i, field) in line.split(',').enumerate() {
        let Some(x) = number(field) else {
            valid &= field.trim().is_empty();
            continue;
        };
        match i {
            0 => e.index = x.round_ties_even() as i32,
            1 => e.pitch = (0.01 * x.max(0.)) as f32,
            2 => e.gain = (0.0078125 * x.max(0.)).powf(0.25) as f32,
            _ => valid = false,
        }
    }
    table.truncate(row);
    table.push(e);
    valid
}

fn parse(path: &Path, text: &str) -> Result<TrainDat, FormatError> {
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(i, s)| (i + 1, strip_comment(s).trim_end_matches(',')))
        .skip_while(|(_, s)| s.is_empty())
        .peekable();
    let Some(&(first, line)) = lines.peek() else {
        return Err(FormatError::parse(path, 1, 1, "Empty train.dat"));
    };
    let mut train = TrainDat::new(header(line));
    if matches!(
        train.format,
        TrainFormat::UnknownBve(_)
            | TrainFormat::Unsupported(_)
            | TrainFormat::OpenBve(-1 | 18231..)
    ) {
        train.warnings.push(warning(
            path,
            first,
            format!("Unrecognized train version: {line}"),
        ));
    }
    if !line.starts_with('#') {
        lines.next();
    }
    let mut section = String::new();
    let mut row = 0;
    for (lineno, line) in lines {
        if line.starts_with('#') {
            section = line.to_ascii_lowercase();
            row = 0;
            if !matches!(
                section.as_str(),
                "#acceleration"
                    | "#performance"
                    | "#deceleration"
                    | "#delay"
                    | "#move"
                    | "#brake"
                    | "#pressure"
                    | "#handle"
                    | "#cockpit"
                    | "#cab"
                    | "#car"
                    | "#device"
                    | "#motor_p1"
                    | "#motor_p2"
                    | "#motor_b1"
                    | "#motor_b2"
            ) {
                train
                    .warnings
                    .push(warning(path, lineno, format!("Unknown section {line}")));
            }
            continue;
        }
        let valid = match section.as_str() {
            "#acceleration" => {
                if line.is_empty() {
                    continue;
                }
                train.acceleration_row(path, lineno, row, line);
                true
            }
            "#motor_p1" => motor_row(&mut train.motor.p1, row, line),
            "#motor_p2" => motor_row(&mut train.motor.p2, row, line),
            "#motor_b1" => motor_row(&mut train.motor.b1, row, line),
            "#motor_b2" => motor_row(&mut train.motor.b2, row, line),
            _ => line.is_empty() || train.scalar(&section, row, line),
        };
        if !valid {
            train.warnings.push(warning(
                path,
                lineno,
                format!("Invalid or unused {section} row {}: {line}", row + 1),
            ));
        }
        row += 1;
    }
    train.finish(path)?;
    Ok(train)
}
