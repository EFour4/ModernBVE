//! Expected values from Plugins/Train.OpenBve/Train/BVE/TrainDatParser.cs,
//! ExtensionsCfgParser.cs and TrainManager/Power/BVE/BVEAccelerationCurve.cs.
#![forbid(unsafe_code)]
use openbve_formats::{FormatError, train::*};
use std::path::Path;

fn sample() -> Result<TrainDat, FormatError> {
    read_train_dat(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train/train.dat"),
        None,
    )
}
fn near(x: f64, y: f64) {
    assert!((x - y).abs() < 1e-9, "{x} != {y}");
}

#[test]
fn acceleration_stages_and_motor_mass_correction() -> Result<(), FormatError> {
    let train = sample()?;
    assert_eq!(train.format, TrainFormat::OpenBve(18230));
    assert_eq!(train.acceleration.len(), 2);
    let c = &train.acceleration[0];
    for (speed, accel) in [
        (-1., 1.),
        (5., 1.5),
        (10., 2.),
        (15., 4. / 3.),
        (20., 1.),
        (40., 0.25),
    ] {
        near(c.output(speed), accel);
    }
    near(train.motor_multiplier(), 2.125);
    near(train.motor_deceleration(), 2.5_f64.sqrt());
    near(train.acceleration[1].v2, 10.);
    Ok(())
}
#[test]
fn bve_1x_exponent_and_bve2_delay() -> Result<(), FormatError> {
    for format in ["BVE1200000", "bve1210000", "BVE1220000"] {
        let train = parse_train_dat(&format!(
            "{format}\n#ACCELERATION\n1,1,18,36,0.5\n1,1,18,36,0.99"
        ))?;
        near(train.acceleration[0].exponent, 4.);
        near(
            train.acceleration[1].exponent,
            1. - 0.99_f64.ln() * 10. * 4.439346232277577,
        );
    }
    for version in ["BVE2000000", "BVE2060000", "BVE4000000"] {
        let train = parse_train_dat(&format!(
            "{version}\n#DELAY\n1,2\n2\n3\n4\n5\n6\n#ACCELERATION\n1,1,18,36,0.5"
        ))?;
        near(train.acceleration[0].exponent, 0.5);
        assert_eq!(train.delays.power.up, [1.]);
        assert_eq!(train.delays.electric_brake.up, 5.);
        assert!(train.delays.loco_brake.up.is_empty());
    }
    Ok(())
}
#[test]
fn openbve_delay_header_cutoffs() -> Result<(), FormatError> {
    for (version, count) in [(1533, 1), (1534, 3), (1829, 3)] {
        let train = parse_train_dat(&format!(
            "OPENBVE{version}\n#delay\n1,2,3\n\n\n\n4,bad,6\n7,8,9\n#handle\n0\n4\n8\n1\n0\n0\n0\n2"
        ))?;
        assert_eq!(train.delays.loco_brake.up.len(), count);
        assert_eq!(train.delays.electric_brake.up, 0.);
        if count == 3 {
            assert_eq!(train.delays.loco_brake.up, [4., 0., 6.]);
        }
        assert_eq!(train.handles.driver_power, 4);
    }
    let train = sample()?;
    assert_eq!(train.delays.loco_brake.down, [1.3, 1.4]);
    assert_eq!(train.delays.electric_brake.up, 0.9);
    assert_eq!(train.delays.brake.down, [0.7, 0.8]);
    Ok(())
}
#[test]
fn brake_controls_and_pneumatics() -> Result<(), FormatError> {
    let train = sample()?;
    assert_eq!(train.brake.system, BrakeSystem::ElectricCommand);
    assert_eq!(train.brake.control, BrakeControl::DelayFilling);
    assert_eq!(train.brake.locomotive, Some(BrakeSystem::AutomaticAir));
    near(train.brake.control_speed, 10.);
    assert_eq!(train.pressure.operating(), 510000.);
    assert_eq!(train.pressure.reservoir_min, 700000.);
    near(train.motion.power_jerk.down, 1.3);
    near(train.motion.brake_jerk.up, 1.6);
    assert_eq!(train.motion.cylinder_rate.down, 180000.);
    assert_eq!(train.handles.kind, HandleType::Single);
    assert_eq!(train.handles.brake, 6);
    assert_eq!(train.handles.driver_power, 1);
    assert_eq!(train.handles.loco_mode, LocoMode::Independent);
    assert_eq!(train.handles.loco_brake, 3);
    assert_eq!(
        train.handles.emergency,
        EmergencyAction::PowerAndReverserNeutral
    );
    Ok(())
}
#[test]
fn automatic_air_and_pipe_fallbacks() -> Result<(), FormatError> {
    let auto = parse_train_dat("#brake\n2\n1\n72\n#handle\n1\n5\n8\n#device\n0\n0\n0\n0\n1")?;
    assert_eq!(auto.format, TrainFormat::MissingHeader);
    assert_eq!(auto.handles.kind, HandleType::Twin);
    assert!(!auto.devices.hold_brake);
    assert_eq!(auto.handles.brake, 2);
    assert_eq!(auto.handles.driver_brake, 3);
    near(auto.brake.control_speed, 0.);
    near(auto.pressure.operating(), 627500.);
    let legacy = parse_train_dat("BVE2060000\n#deceleration\n3.6")?;
    near(legacy.pressure.operating(), 490000.);
    near(legacy.performance.deceleration, 1.);
    near(legacy.performance.static_friction, 0.35);
    Ok(())
}
#[test]
fn protection_doors_and_cab_position() -> Result<(), FormatError> {
    let t = sample()?;
    let d = t.devices;
    assert!(d.ats_sn && d.ats_p && d.atc && d.eb && d.constant_speed && d.hold_brake);
    assert_eq!(d.readhesion, Readhesion::C);
    assert_eq!(d.pass_alarm, PassAlarm::Loop);
    assert_eq!(d.open, DoorMode::Automatic);
    assert_eq!(d.close, DoorMode::Manual);
    assert_eq!((d.door_width_mm, d.door_tolerance_mm), (1350., 250.));
    assert_eq!(t.cab.car, CarIndex(2));
    assert_eq!(t.cab.position.to_array(), [-0.25, 1.5, 9.3]);
    near(t.car.exposed_area, 7.8);
    near(t.car.unexposed_area, 2.4);
    near(t.performance.static_friction, 0.31);
    near(t.performance.rolling_resistance, 0.002);
    near(t.performance.drag, 1.4);
    Ok(())
}
#[test]
fn motor_sound_table_units_and_rounding() -> Result<(), FormatError> {
    let t = sample()?;
    assert_eq!(
        t.motor.p1[0],
        MotorEntry {
            index: 3,
            pitch: 1.5,
            gain: 0.5
        }
    );
    assert_eq!(
        t.motor.p2[0],
        MotorEntry {
            index: -1,
            pitch: 0.,
            gain: 0.
        }
    );
    assert_eq!(
        t.motor.b1[0],
        MotorEntry {
            index: 6,
            pitch: 1.,
            gain: 1.
        }
    );
    assert_eq!(t.motor.b2[0].index, 4);
    Ok(())
}
#[test]
fn train_xml_couplers_attach_to_preceding_cars_and_preserve_unlisted_defaults()
-> Result<(), FormatError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train/uncouple.xml");
    let mut consist = sample()?.consist()?;
    let device = consist.apply_train_xml(&path, CarIndex(1))?;
    assert_eq!(device.map(|s| s.intervention_time), Some(21.));
    let first = &consist.cars[0].coupler;
    assert!(!first.can_uncouple);
    assert_eq!(first.distances, [0.2, 0.35]);
    assert_eq!(first.behaviour, UncouplingBehaviour::Emergency);
    let next = &consist.cars[1].coupler;
    assert!(next.can_uncouple);
    assert_eq!(
        next.behaviour,
        UncouplingBehaviour::ReleasedUncoupledConsist
    );
    assert_eq!(next.distances, [0.25; 2]);
    let default = &consist.cars[2].coupler;
    assert!(default.can_uncouple);
    assert_eq!(
        default.behaviour,
        UncouplingBehaviour::EmergencyUncoupledConsist
    );
    Ok(())
}

#[test]
fn extensions_consist_and_reversals() -> Result<(), FormatError> {
    let train = sample()?;
    let consist = read_extensions_cfg(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train/extensions.cfg"),
        None,
        &train,
    )?;
    let cars = &consist.cars;
    assert_eq!(
        cars.iter().map(|c| c.motor).collect::<Vec<_>>(),
        [false, true, false, true, false]
    );
    assert_eq!(cars[1].mass, 40000.);
    assert_eq!(cars[2].mass, 30000.);
    let front = &cars[0];
    assert!(
        front
            .body
            .object
            .as_deref()
            .is_some_and(|p| p.ends_with("front.b3d") && p.is_file())
    );
    assert_eq!(front.body.object, front.rear_bogie.object);
    assert!(front.coupler.object.is_none());
    assert!(
        consist
            .warnings
            .iter()
            .any(|w| w.message.contains("joint.animated"))
    );
    assert!(front.visible_from_interior && front.loading_sway && front.body.reversed);
    assert_eq!(front.body.axles, [-8., 7.5]);
    assert_eq!(front.beacon_receiver, 11.5);
    assert_eq!(front.rear_bogie.axles, [-0.9, 1.3]);
    assert_eq!(front.front_bogie.axles, [-1.4, 1.]);
    assert_eq!(front.coupler.distances, [0.23, 0.35]);
    assert_eq!(cars[1].length, 24.);
    assert!(!cars[1].loading_sway);
    assert!(cars[2].loading_sway);
    // C# retains train.dat axles when Length is present without Axles.
    assert_eq!(cars[1].body.axles, [-8.4, 8.4]);
    Ok(())
}
#[test]
fn distributed_traction_and_default_coupler() -> Result<(), FormatError> {
    for (motors, trailers, front, expected) in [
        (1, 3, 0, vec![3]),
        (2, 1, 0, vec![1, 2]),
        (2, 2, 1, vec![0, 3]),
        (3, 4, 0, vec![1, 4, 6]),
        // TrainDatParser computes 1 + 5/3, then carries Ceiling's error.
        // The final y is 8.0000000000000018 on .NET and rounds up to 9.
        (4, 5, 1, vec![0, 3, 6]),
    ] {
        let t = parse_train_dat(&format!(
            "BVE2060000\n#CAR\n40\n{motors}\n30\n{trailers}\n20\n{front}"
        ))?;
        let c = t.consist()?;
        assert_eq!(
            c.cars
                .iter()
                .enumerate()
                .filter_map(|(i, car)| car.motor.then_some(i))
                .collect::<Vec<_>>(),
            expected
        );
        near(c.cars[0].coupler.distances[0], 0.27);
        near(c.cars[0].coupler.distances[1], 0.33);
    }
    Ok(())
}

#[test]
fn duplicate_keys_and_partial_vectors() -> Result<(), FormatError> {
    let t = parse_train_dat("OPENBVE\n#car\n30\n1")?;
    let c = parse_extensions_cfg(
        "[Exterior]\n0=first.csv\n0=second.csv\n[Car0]\nLength=23\nLength=25\nAxles=bad,5\n[Bogie0]\nAxles=-1,0.9\nReversed=1\n[Coupler0]\nDistances=0.2,0.2",
        &t,
    )?;
    let car = &c.cars[0];
    assert_eq!(car.length, 23.);
    assert_eq!(car.body.object.as_deref(), Some(Path::new("second.csv")));
    assert_eq!(car.body.axles, [0., 5.]);
    assert_eq!(car.rear_bogie.axles, [-1., 0.9]);
    assert_eq!(car.coupler.distances, [0.2, 0.2]);
    assert!(c.warnings.len() >= 3);
    Ok(())
}

#[test]
fn invalid_entries_and_unknown_commands_are_diagnosed() -> Result<(), FormatError> {
    let t = parse_train_dat("OPENBVE\n#cab\n0\n0\n0\n9\n#car\n-1\n1\n#mystery\nverbatim")?;
    assert_eq!(t.cab.car, CarIndex(0));
    assert_eq!(t.car.motor_mass, 1.);
    assert!(t.warnings.iter().any(|w| w.message.contains("verbatim")));
    let c = parse_extensions_cfg(
        "[bogie2]\nobject=x\n[car0]\naxles=9,-1\nObject=a.x\nFoo=bar\n[coupler0]\ndistances=4,3",
        &t,
    )?;
    assert_eq!(c.cars[0].body.axles, [-8., 8.]);
    assert!(c.warnings.len() >= 4);
    assert!(parse_train_dat("OPENBVE\n#car\n1\n1e100").is_err());
    Ok(())
}

#[test]
fn train_dat_matches_compiled_csharp_curve_trace() -> Result<(), Box<dyn std::error::Error>> {
    // fixtures/train/generate.ps1 extracts the real #acceleration switch arm
    // and evaluates both rows through TrainManager's BveAccelerationCurve.
    let open = sample()?;
    let legacy = parse_train_dat(
        &include_str!("fixtures/train/train.dat").replace("OPENBVE 18230", "BVE1200000"),
    )?;
    let rows: Vec<_> = include_str!("fixtures/train/curves.txt").lines().collect();
    assert_eq!(rows.len(), 32);
    for (i, line) in rows.iter().enumerate() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let train = match fields[0] {
            "openBVE" => &open,
            "BVE1200000" => &legacy,
            other => return Err(format!("unknown format {other}").into()),
        };
        near(
            train.acceleration[(i / 8) % 2].output(fields[1].parse()?),
            fields[2].parse()?,
        );
    }
    Ok(())
}

// TrainXmlParser.CarNode.cs, TrainXmlParser.cs:195-214. Resolve relative
// to each declaring file, reverse only the specified car and its axles.
#[test]
fn xml_exteriors_and_driver_view_use_the_declaring_car_directory()
-> Result<(), Box<dyn std::error::Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train");
    let mut consist = sample()?.consist()?;
    consist.apply_train_xml(&folder.join("views.xml"), CarIndex(0))?;
    let front = folder.join("front.b3d").canonicalize()?;
    for car in &consist.cars[..2] {
        assert_eq!(car.body.object.as_ref(), Some(&front));
    }
    assert!(!consist.cars[0].body.reversed);
    assert!(consist.cars[1].body.reversed);
    assert_eq!(consist.cars[1].body.axles, [-8., 6.]);
    assert_eq!(
        consist.driver_view.animated,
        Some(folder.join("cars/instruments.animated").canonicalize()?)
    );
    assert_eq!(
        consist.driver_view.position,
        Some([-0.45, 1.6, consist.cars[0].length * 0.5 - 0.8])
    );
    assert_eq!(
        consist.driver_view.direction,
        [std::f64::consts::FRAC_PI_2, 0., 0.]
    );
    assert!(consist.cars[2].body.object.is_none());
    assert!(
        consist
            .warnings
            .iter()
            .any(|w| w.message.contains("missing.b3d"))
    );
    Ok(())
}

// Positive controls for the runtime_audit example. TrainXmlParser.cs attaches
// each coupler to the preceding car. A linked driver can appear after it.
#[test]
fn interleaved_xml_coupler_preserves_driver_and_following_car_indices()
-> Result<(), Box<dyn std::error::Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train");
    let dat = sample()?;
    let mut consist = dat.consist()?;
    consist.apply_train_xml(&folder.join("audit.xml"), dat.cab.car)?;
    assert_eq!(consist.cars.len(), 5);
    assert_eq!(consist.cars[0].coupler.distances, [0.25, 0.35]);
    assert_eq!(
        consist.driver_view.animated,
        Some(folder.join("cars/instruments.animated").canonicalize()?)
    );
    assert_eq!(consist.cars[3].body.axles, [-6., 5.]);
    near(consist.cars[4].length, 19.);
    near(consist.cars[4].beacon_receiver, 9.5);
    Ok(())
}
