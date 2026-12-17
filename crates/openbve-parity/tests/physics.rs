//! Differential single-car traces from TrainManager/Car/CarBase.UpdateSpeed,
//! BVEAxle, BVEMotorCar, CarBrake and its three air brake types. On Windows, run
//! tests/fixtures/physics/generate.ps1 to compile and execute the C# methods.
//! Compare post-tick values. TrainBase.Physics moves using the pre-tick speed.
#![forbid(unsafe_code)]

use openbve_formats::train::{BrakeSystem, read_train_dat};
use openbve_sim::{Axle, Controls, Direction, STEP, Track, Train};
use std::{error::Error, path::Path};

type TestResult = Result<(), Box<dyn Error>>;

#[test]
fn eight_car_p2_restart_and_service_stop_on_thirty_per_mille() -> TestResult {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/physics");
    let mut dat = read_train_dat(&dir.join("train.dat"), None)?;
    dat.car.motors = 4;
    dat.car.trailers = 4;
    dat.car.front_motor = false;
    dat.handles.power = 2;
    dat.brake.control_speed = 1. / 3.6;
    let mut first = dat.acceleration[0];
    first.a0 *= 0.5;
    first.a1 *= 0.5;
    dat.acceleration.insert(0, first);
    assert_eq!(dat.motor_multiplier(), 1.75);
    let mut train = Train::new(dat, 1000., 0.)?;
    let slope = 0.03_f64;
    let track = Track {
        axles: [Axle {
            direction_y: slope / slope.hypot(1.),
            up_y: 1. / slope.hypot(1.),
            density: 1.225,
            ..Default::default()
        }; 2],
        gravity: 9.80665,
        ..Default::default()
    };
    let mut tick = 0;
    for line in std::fs::read_to_string(dir.join("consist.txt"))?.lines() {
        let mut fields = line.split_whitespace();
        let when = fields.next().ok_or("missing tick")?.parse::<usize>()?;
        while tick < when {
            let braking = tick >= 1800;
            train.step(
                Controls {
                    power: if braking { 0 } else { 2 },
                    brake: u32::from(braking),
                    ..Default::default()
                },
                track,
            );
            tick += 1;
        }
        let cars = train.cars();
        for (field, actual) in [
            ("front", train.position()),
            ("velocity", train.speed()),
            ("acceleration", train.acceleration()),
            ("perceived", cars[0].perceived_speed),
            ("motor", cars[1].motor_acceleration),
            ("trailer BC", cars[0].brake.pressures().cylinder),
            ("motor BC", cars[1].brake.pressures().cylinder),
        ] {
            let expected = fields.next().ok_or("missing sample")?.parse::<f64>()?;
            assert!(
                (actual - expected).abs() < 1e-7,
                "tick {tick} {field}: {actual} vs {expected}"
            );
        }
        assert!(fields.next().is_none());
    }
    assert_eq!(tick, 2437);
    assert_eq!(train.speed(), 0.);
    assert!((train.position() - 1100.).abs() < 0.2);
    Ok(())
}

fn compare(
    name: &str,
    speed: f64,
    slope: f64,
    front_adhesion: f64,
    final_tick: usize,
) -> TestResult {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/physics");
    let mut dat = read_train_dat(&dir.join("train.dat"), None)?;
    // Same charged equipment and car. Swap the valve and handle for the
    // two service applications below the electric brake control speed.
    match name {
        "hold" => dat.devices.hold_brake = true,
        "constant" => dat.devices.constant_speed = true,
        "automatic" => {
            dat.brake.system = BrakeSystem::AutomaticAir;
            dat.handles.brake = 3;
        }
        "straight" => dat.brake.system = BrakeSystem::StraightAir,
        _ => {}
    }
    let mut train = Train::new(dat, 0., speed)?;
    assert_eq!(STEP, 1. / 120.);
    let brake = match name {
        "automatic" => 2,
        "straight" | "service" | "regen" | "emergency" => 1,
        _ => 0,
    };
    let braking = brake > 0;
    let mut controls = Controls {
        power: u32::from(matches!(name, "power" | "slip" | "constant")),
        hold: false,
        brake,
        emergency: name == "emergency",
        direction: Direction::Forward,
    };
    let track = Track {
        gravity: 9.80665,
        axles: [front_adhesion, 1.].map(|adhesion| Axle {
            direction_y: slope,
            up_y: (1. - slope * slope).sqrt(),
            density: 1.225,
            adhesion,
            ..Default::default()
        }),
        ..Default::default()
    };

    let traces = std::fs::read_to_string(dir.join("traces.txt"))?;
    let mut tick = 0;
    let mut samples = 0;
    for line in traces.lines() {
        let [
            case,
            when,
            position,
            velocity,
            motor,
            perceived,
            cylinder,
            front,
            rear,
        ]: [&str; 9] = line
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| "invalid train trace")?;
        if case != name {
            continue;
        }
        let when = when.parse::<usize>()?;
        assert!(when > tick && when <= final_tick);
        while tick < when {
            train.set_constant_speed(name == "constant" && (120..420).contains(&tick));
            controls.hold = name == "hold" && (120..840).contains(&tick);
            if braking {
                assert!(train.speed() > 0., "{name} stopped early at tick {tick}");
            }
            train.step(controls, track);
            tick += 1;
        }
        let [car] = train.cars() else {
            return Err("expected one motor car".into());
        };
        for (field, actual, value) in [
            ("distance (m)", train.position(), position),
            ("speed (m/s)", train.speed(), velocity),
            ("motor acceleration (m/s²)", car.motor_acceleration, motor),
            ("perceived speed (m/s)", car.perceived_speed, perceived),
            ("cylinder (Pa)", car.brake.pressures().cylinder, cylinder),
        ] {
            let expected = value.parse::<f64>()?;
            let tolerance = 1e-10 * expected.abs().max(1.);
            assert!(
                (actual - expected).abs() <= tolerance,
                "{name} tick {tick} {field}: Rust {actual}, C# {expected}"
            );
        }
        let slips = [front, rear].map(|s| s.to_ascii_lowercase());
        assert_eq!(
            car.slip,
            [slips[0].parse::<bool>()?, slips[1].parse::<bool>()?],
            "{name} tick {tick}"
        );
        samples += 1;
    }
    assert_eq!(tick, final_tick);
    assert_eq!(samples, final_tick.div_ceil(120) + 2);
    if braking {
        assert_eq!(train.speed(), 0.);
    }
    Ok(())
}

#[test]
fn downhill_hold_below_regenerative_control_speed_and_release() -> TestResult {
    compare("hold", 5., -0.03 / 0.03_f64.hypot(1.), 1., 960)
}

#[test]
fn constant_speed_output_feedback_and_release() -> TestResult {
    compare("constant", 3., 0., 1., 480)
}

#[test]
fn power_across_all_acceleration_stages() -> TestResult {
    compare("power", 0., 0., 1., 4800)
}

#[test]
fn front_wheel_slip_and_perceived_speed() -> TestResult {
    compare("slip", 5., 0., 0.1, 240)
}

#[test]
fn coasting_up_grade_with_rolling_and_air_resistance() -> TestResult {
    compare("grade", 16., 0.014, 1., 1200)
}

#[test]
fn full_service_distance_below_motor_cutoff() -> TestResult {
    compare("service", 9., 0., 1., 1126)
}

#[test]
fn regenerative_to_pneumatic_stopping_distance() -> TestResult {
    compare("regen", 25., 0., 1., 2294)
}

#[test]
fn emergency_stopping_distance() -> TestResult {
    compare("emergency", 25., 0., 1., 2137)
}

#[test]
fn automatic_air_service_distance() -> TestResult {
    compare("automatic", 9., 0., 1., 966)
}

#[test]
fn electromagnetic_straight_air_service_distance() -> TestResult {
    compare("straight", 9., 0., 1., 1065)
}
