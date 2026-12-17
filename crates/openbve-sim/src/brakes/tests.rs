use super::*;
use openbve_formats::train::parse_train_dat;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn train(system: u32) -> Result<TrainDat, Box<dyn std::error::Error>> {
    Ok(parse_train_dat(&format!(
        "OPENBVE 18230\n#ACCELERATION\n0.9,0.9,36,72,2\n#PERFORMANCE\n3.6\n#BRAKE\n{system}\n0\n0\n#PRESSURE\n400\n450\n700\n800\n500\n#HANDLE\n0\n1\n4\n"
    ))?)
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-8, "{a} != {b}");
}

#[test]
fn hold_feedback_uses_signed_speed_half_second_sampling_and_regeneration_priority() -> TestResult {
    let mut brake = Brake::new(&train(1)?, true);
    let mut step = |time, enabled, acceleration, speed, motor| {
        let mut output = BrakeOutput {
            motor,
            pneumatic: 0.,
        };
        brake.apply_hold(&mut output, enabled, time, acceleration, speed);
        close(output.pneumatic, 0.);
        output.motor
    };
    close(step(10., true, -0.25, -1., 0.), 0.2);
    close(step(10.49, true, -1., -1., 0.), 0.2);
    close(step(10.5, true, -1., -1., 0.), 0.5);
    close(step(11., true, -1., 0., 0.), 0.5);
    close(step(11.1, true, -1., -1., 0.125), 0.125);
    close(step(11.49, true, -1., -1., 0.), 0.);
    close(step(11.5, true, 0.5, 1., 0.), 0.4);
    close(step(11.6, false, 0.5, 1., 0.), 0.);
    close(step(12., true, -1., 1., 0.), 0.);
    Ok(())
}

#[test]
fn driver_locomotive_brake_combines_normalized_notches_and_only_changes_driver() -> TestResult {
    // BrakeSystem.cs 100-216. A 4-notch train with a 2-notch locomotive handle.
    for (mode, brake, loco, expected) in [
        (LocoMode::Combined, 1, 1, 2),
        (LocoMode::Combined, 3, 1, 3),
        (LocoMode::Independent, 3, 1, 2),
        (LocoMode::Independent, 4, 0, 0),
        (LocoMode::Blocking, 4, 1, 2),
        (LocoMode::Blocking, 3, 0, 3),
    ] {
        let mut dat = train(1)?;
        dat.brake.locomotive = Some(BrakeSystem::StraightAir);
        dat.handles.loco_mode = mode;
        dat.handles.loco_brake = 2;
        let mut driver = Brake::for_car(&dat, true, true);
        let mut trailer = Brake::for_car(&dat, false, false);
        let mut reference = Brake::new(&train(0)?, true);
        driver.set_loco_brake(loco);
        for _ in 0..60 {
            let output = driver.step_actual(0.01, 15., brake, false, true);
            reference.step_actual(0.01, 15., expected, false, true);
            trailer.step_actual(0.01, 15., brake, false, false);
            close(driver.pressures().cylinder, reference.pressures().cylinder);
            close(driver.pressures().straight, reference.pressures().straight);
            close(trailer.pressures().straight, f64::from(brake) * 100_000.);
            let motor = if loco > 0 { loco * 2 } else { brake };
            close(output.motor, f64::from(motor) * 0.125);
        }
        let eb = driver.step_actual(0.01, 15., 4, true, true);
        close(eb.motor, 0.);
        assert!(eb.pneumatic > 0.);
    }
    Ok(())
}

#[test]
fn locomotive_air_driver_selects_release_lap_service_and_absent_is_inert() -> TestResult {
    let mut dat = train(2)?;
    let mut plain = crate::Train::new(dat.clone(), 0., 0.)?;
    plain.set_loco_brake(9);
    assert_eq!((plain.loco_brake(), plain.loco_brake_limit()), (0, 0));
    dat.brake.locomotive = Some(BrakeSystem::AutomaticAir);
    dat.handles.loco_brake = 3;
    let mut engine = crate::Train::new(dat, 0., 0.)?;
    engine.set_loco_brake(9);
    assert_eq!((engine.loco_brake(), engine.loco_brake_limit()), (2, 2));
    let tick = |train: &mut crate::Train| {
        train.step(crate::Controls::default(), crate::Track::default());
        train.cars()[0].brake.pressures().equalizing
    };
    let service = tick(&mut engine);
    assert!(service < 502_500.);
    engine.set_loco_brake(1);
    close(tick(&mut engine), service);
    engine.set_loco_brake(0);
    assert!(tick(&mut engine) > service);
    Ok(())
}

#[test]
fn electric_command_half_notch_draws_from_main_and_exhausts_to_zero() -> TestResult {
    let mut brake = Brake::new(&train(1)?, true);
    let output = brake.step_actual(0.01, 20., 2, false, false);
    // ElectricCommandBrake.Update charges at 0.3 of the train.dat rate and
    // evaluates GetRate against the emergency limit, even in service.
    let expected = 1350. * (1.01 - (5. / 9.) * (5. / 9.));
    close(brake.pressures().cylinder, expected);
    close(brake.pressures().main, 800_000. - expected * 0.015);
    close(brake.pressures().straight, 200_000.);
    close(output.pneumatic, expected / 400_000.);
    close(output.motor, 0.);
    for _ in 0..100 {
        brake.step_actual(0.01, 20., 0, false, false);
    }
    close(brake.pressures().cylinder, 0.);
    Ok(())
}

#[test]
fn straight_air_has_separate_auxiliary_supply_and_lagging_pipe() -> TestResult {
    let mut brake = Brake::new(&train(0)?, true);
    brake.step_actual(0.01, 20., 4, false, false);
    let p = brake.pressures();
    close(p.main, 800_000.);
    close(p.cylinder, 1363.5);
    close(p.auxiliary, 487_500. - 136.35);
    close(p.straight, 4500. * (1.01 - 1. / 81.));
    brake.step_actual(0.01, 20., 4, true, true);
    let eb = brake.pressures();
    assert!(eb.equalizing < p.equalizing && eb.cylinder > p.cylinder);
    // StraightAirPipe has its own 5 kPa deadband.
    close(eb.straight, p.straight);
    Ok(())
}

#[test]
fn automatic_air_service_lap_release_follow_pipe_gradient() -> TestResult {
    let mut brake = Brake::new(&train(2)?, true);
    brake.step(0.01, 20., 2, false, true);
    close(brake.pressures().equalizing, 502_500.);
    brake.step(0.01, 20., 2, false, true);
    close(brake.pressures().equalizing, 502_500. - 757.5);
    close(brake.pressures().cylinder, 0.);
    for _ in 0..100 {
        let out = brake.step(0.01, 20., 2, false, true);
        close(out.motor, 0.);
    }
    let applied = brake.pressures();
    assert!(applied.cylinder > 0. && applied.pipe < applied.auxiliary);
    for _ in 0..100 {
        brake.step(0.01, 20., 1, false, true);
    }
    close(brake.pressures().equalizing, applied.equalizing);
    for _ in 0..1000 {
        brake.step(0.01, 20., 0, false, true);
    }
    assert!(brake.pressures().pipe > applied.pipe);
    close(brake.pressures().cylinder, 0.);
    Ok(())
}

#[test]
fn regenerative_delay_strict_threshold_and_emergency_override() -> TestResult {
    let mut dat = train(1)?;
    dat.brake.control = BrakeControl::ClosingValve;
    dat.brake.control_speed = 5.;
    dat.delays.electric_brake.up = 0.125;
    let mut brake = Brake::new(&dat, true);
    for _ in 0..2 {
        close(brake.step_actual(0.0625, -6., 4, false, true).motor, 0.);
    }
    close(brake.step_actual(0.0625, -6., 4, false, true).motor, 0.5);
    close(brake.pressures().cylinder, 0.);
    // Motor cutoff is inclusive, closing valve cutoff exclusive.
    let boundary = brake.step_actual(0.01, 5., 4, false, true);
    close(boundary.motor, 0.5);
    assert!(boundary.pneumatic > 0.);
    let eb = brake.step_actual(0.01, 6., 4, true, true);
    close(eb.motor, 0.);
    assert!(eb.pneumatic > boundary.pneumatic);
    close(brake.pressures().straight, 450_000.);
    Ok(())
}

#[test]
fn delay_filling_blends_motor_shortfall_only_on_motors() -> TestResult {
    let mut dat = train(1)?;
    dat.brake.control = BrakeControl::DelayFilling;
    let mut motor = Brake::new(&dat, true);
    let mut trailer = Brake::new(&dat, false);
    for _ in 0..1000 {
        close(trailer.step_actual(0.01, 10., 4, false, true).motor, 0.);
        motor.step_actual(0.01, 10., 4, false, true);
    }
    assert!((195_000.0..=200_000.0).contains(&motor.pressures().cylinder));
    assert!((395_000.0..=400_000.0).contains(&trailer.pressures().cylinder));
    Ok(())
}

#[test]
fn notched_handles_queue_changes_by_due_time_and_one_per_tick() {
    let delays = UpDown {
        up: vec![0.25],
        down: vec![0., 0.125],
    };
    let mut handle = NotchedHandle::default();
    let sequence: Vec<_> = [4, 4, 4, 4, 0, 0, 0]
        .into_iter()
        .map(|n| handle.step(0.125, n, &delays, 1))
        .collect();
    assert_eq!(sequence, [0, 0, 1, 4, 4, 3, 0]);
}

#[test]
fn emergency_bypasses_notch_delay_and_cuts_regeneration() -> TestResult {
    let mut dat = train(1)?;
    dat.delays.brake.up = vec![1.];
    let mut brake = Brake::new(&dat, true);
    let service = brake.step(0.01, 20., 4, false, true);
    assert_eq!(service, BrakeOutput::default());
    let eb = brake.step(0.01, 20., 4, true, true);
    assert_eq!(brake.actual_notch(), 0);
    close(eb.motor, 0.);
    close(brake.pressures().cylinder, 4545.);
    close(brake.pressures().equalizing, 502_500. - 3787.5);
    Ok(())
}

#[test]
fn compressor_runs_after_crossing_lower_threshold_until_above_upper() -> TestResult {
    let mut brake = Brake::new(&train(0)?, true);
    brake.p.main = 699_999.;
    brake.step(0.01, 0., 0, false, false);
    close(brake.pressures().main, 699_999.);
    for _ in 0..2002 {
        brake.step(0.01, 0., 0, false, false);
    }
    close(brake.pressures().main, 800_049.);
    assert!(!brake.compressor);
    Ok(())
}

#[test]
fn automatic_brake_reaches_unpowered_trailer_through_shared_pipe() -> TestResult {
    let mut dat = train(2)?;
    dat.car.trailers = 1;
    dat.car.motor_mass = 40_000.;
    dat.car.trailer_mass = 30_000.;
    let mut consist = crate::Train::new(dat, 0., 20.)?;
    let controls = crate::Controls {
        brake: 2,
        ..Default::default()
    };
    for _ in 0..120 {
        consist.step(controls, crate::Track::default());
    }
    let [motor, trailer] = consist.cars() else {
        return Err("expected a two-car consist".into());
    };
    assert!(motor.brake.main_equipment && !trailer.brake.main_equipment);
    let motor = motor.brake.pressures();
    let trailer = trailer.brake.pressures();
    close(motor.pipe, trailer.pipe);
    assert!(trailer.pipe < 500_000. && trailer.cylinder > 0.);
    Ok(())
}
