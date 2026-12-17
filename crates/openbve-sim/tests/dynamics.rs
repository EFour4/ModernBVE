use openbve_formats::train::{CarIndex, Readhesion, TrainDat, parse_train_dat};
use openbve_sim::*;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn inverter_limits_effort_and_tracks_wheel_speed() -> Result {
    let low = InverterPoint {
        speed: 0.,
        volts: 0.,
        hertz: 0.,
        effort: 30_000.,
    };
    let high = InverterPoint {
        speed: 20.,
        volts: 600.,
        hertz: 80.,
        effort: 10_000.,
    };
    assert!(Inverter::new(vec![high, low]).is_err());
    let drive = Inverter::new(vec![low, high])?;
    assert_eq!(drive.sample(-25.), high);
    let mut dat = spec()?;
    dat.motion.power_jerk.up = 1000.;
    let mut train = Train::new(dat, 0., 10.)?;
    train.set_inverter(Some(drive));
    train.step(
        Controls {
            power: 1,
            ..Default::default()
        },
        Track::default(),
    );
    let car = &train.cars()[0];
    let point = car.inverter_output.ok_or("no drive output")?;
    assert_eq!(
        (point.hertz, point.volts, car.tractive_effort()),
        (40., 300., 20_000.)
    );
    train.step(Controls::default(), Track::default());
    assert!(train.cars()[0].inverter_output.is_none());
    Ok(())
}

fn spec() -> std::result::Result<TrainDat, openbve_formats::FormatError> {
    parse_train_dat(
        "OPENBVE\n#ACCELERATION\n3.6,7.2,36,72,2\n#CAR\n40\n1\n30\n0\n20\n1\n#HANDLE\n0\n1\n8\n#PERFORMANCE\n3.6\n0.35\n\n0\n0",
    )
}

#[test]
fn combined_handle_hold_is_optional_and_yields_to_service_and_emergency() -> Result {
    let mut dat = parse_train_dat(
        "OPENBVE 18230\n#ACCELERATION\n3.6,3.6,36,72,2\n#CAR\n40\n1\n30\n0\n20\n1\n#HANDLE\n1\n1\n8\n#BRAKE\n1\n0\n72\n#DEVICE\n0\n0\n0\n0\n1",
    )?;
    assert!(dat.devices.hold_brake);
    assert_eq!(dat.handles.brake, 7);
    let mut fitted = Train::new(dat.clone(), 0., 10.)?;
    dat.devices.hold_brake = false;
    let mut plain = Train::new(dat, 0., 10.)?;
    let hold = Controls {
        power: 1,
        hold: true,
        ..Default::default()
    };
    let downhill = Track {
        axles: [Axle {
            direction_y: -0.03,
            ..Default::default()
        }; 2],
        ..Default::default()
    };
    for _ in 0..120 {
        plain.step(hold, downhill);
        fitted.step(hold, downhill);
    }
    assert!(plain.cars()[0].motor_acceleration > 0.);
    assert!(fitted.cars()[0].motor_acceleration < 0.);
    assert_eq!(fitted.cars()[0].brake.pressures().cylinder, 0.);
    for emergency in [false, true] {
        let mut braking = Train::new(fitted.specification().clone(), 0., 10.)?;
        for _ in 0..120 {
            braking.step(
                Controls {
                    hold: true,
                    brake: u32::from(!emergency),
                    emergency,
                    ..Default::default()
                },
                downhill,
            );
        }
        assert_eq!(braking.cars()[0].motor_acceleration, 0.);
        assert!(braking.cars()[0].brake.pressures().cylinder > 0.);
    }
    Ok(())
}

#[test]
fn cab_pitch_and_driver_body_follow_acceleration_and_signed_curvature() -> Result {
    let mut dat = spec()?;
    dat.motion.power_jerk.up = 1000.;
    let mut train = Train::new(dat.clone(), 0., 10.)?;
    let mut mirror = Train::new(dat.clone(), 0., 10.)?;
    let mut s_bend = Train::new(dat, 0., 10.)?;
    let track = |front, rear| Track {
        axles: [front, rear].map(|radius| Axle {
            radius,
            ..Default::default()
        }),
        ..Default::default()
    };
    let controls = Controls {
        power: 1,
        ..Controls::default()
    };
    for i in 1..=90 {
        train.step(controls, track(100., 0.));
        mirror.step(controls, track(-200., -200.));
        s_bend.step(controls, track(100., -100.));
        if i == 1 {
            // CarBase.cs:980-1036 fast/slow jerk, angular rate limited to target error.
            let pitch = train.render(CarIndex(0), 1.).ok_or("no cab")?.pitch;
            assert!((pitch - 0.03 * (-0.8 * STEP).atan() * STEP).abs() < 1e-15);
        }
        if i <= 20 {
            // Damping(6,0.3) does not retarget before 1/6 second.
            assert_eq!(train.driver_motion(1.), DriverMotion::default());
        }
    }
    let motion = train.driver_motion(1.);
    assert!(motion.pitch > 0. && motion.roll < 0.);
    assert_eq!(motion.roll, -mirror.driver_motion(1.).roll);
    assert_eq!(s_bend.driver_motion(1.).roll, 0.);
    assert_eq!(
        train.driver_motion(0.5).pitch,
        0.5 * (motion.pitch + train.driver_motion(0.).pitch)
    );
    Ok(())
}

#[test]
fn notch_curve_and_consist_mass_compensation() -> Result {
    let mut dat = spec()?;
    dat.car.trailers = 1;
    dat.motion.power_jerk.up = 1000.;
    for (speed, target) in [(0., 1.), (5., 1.5), (15., 20. / 15.), (40., 0.25)] {
        let mut train = Train::new(dat.clone(), 0., speed)?;
        train.step(
            Controls {
                power: 1,
                ..Default::default()
            },
            Track::default(),
        );
        // Until coupler slack is exhausted, TrainBase.CurrentSpeed is the
        // arithmetic mean. Momentum still reflects the requested effort.
        let motor = train.render(CarIndex(0), 1.).ok_or("motor")?.speed;
        let trailer = train.render(CarIndex(1), 1.).ok_or("trailer")?.speed;
        let center_speed = (motor * 40. + trailer * 30.) / 70.;
        assert!((center_speed - speed - STEP * target).abs() < 1e-12);
        assert_eq!(train.speed(), 0.5 * (motor + trailer));
        assert_eq!(trailer, speed);
        assert!((train.cars()[0].tractive_effort() - 70_000. * target).abs() < 1e-8);
        assert_eq!(train.cars()[1].tractive_effort(), 0.);
    }
    Ok(())
}

#[test]
fn grade_holds_back_a_train_when_commanded_effort_is_below_gravity() -> Result {
    // TrainDatParser.cs:1469 compensates for trailer mass. CarBase.cs:1204,
    // 1433,1535 resolve grade against that effort. On a 30 per mille grade
    // even before rolling losses 1 km/h/s is insufficient for a restart.
    let mut dat = spec()?;
    dat.car.motors = 4;
    dat.car.trailers = 4;
    dat.car.motor_mass = 37_000.;
    dat.car.trailer_mass = 37_000.;
    dat.motion.power_jerk.up = 1000.;
    let mut track = Track::default();
    let slope = 0.030_f64;
    let direction = slope / slope.hypot(1.);
    for axle in &mut track.axles {
        axle.direction_y = direction;
    }
    for kmh_s in [1., 2.] {
        dat.acceleration[0].a0 = kmh_s / 3.6;
        let mut train = Train::new(dat.clone(), 0., 0.)?;
        train.step(
            Controls {
                power: 1,
                ..Default::default()
            },
            track,
        );
        let expected = kmh_s / 3.6 - track.gravity * direction;
        assert!((train.acceleration() - expected).abs() < 1e-10);
        assert_eq!(train.speed() > 0., kmh_s > 1.);
    }
    Ok(())
}

#[test]
fn axle_slip_readhesion_and_perceived_speed() -> Result {
    let mut dat = spec()?;
    dat.devices.readhesion = Readhesion::A;
    let mut train = Train::new(dat, 0., 0.)?;
    let mut track = Track::default();
    track.axles[0].adhesion = 0.1;
    let drive = Controls {
        power: 1,
        ..Default::default()
    };
    train.step(drive, track);
    assert_eq!(train.cars()[0].slip, [true, false]);
    assert!(train.cars()[0].perceived_speed > 0.);
    assert_eq!(train.speed(), 0.);
    for _ in 0..119 {
        train.step(drive, track);
    }
    assert_eq!(train.speed(), 0.);
    for _ in 0..5 {
        train.step(drive, track);
    }
    assert!(train.speed() > 0.);
    Ok(())
}

#[test]
fn grade_drag_curve_tunnel_and_reverse() -> Result {
    let mut dat = spec()?;
    dat.performance.drag = 1.;
    dat.car.exposed_area = 8.;
    let track = Track {
        gravity: 10.,
        axles: [Axle {
            direction_y: 0.01,
            density: 1.,
            radius: 200.,
            ..Default::default()
        }; 2],
        curve_coefficient: 0.5,
        tunnel_drag_factor: 2.,
        ..Default::default()
    };
    for v in [10., -10.] {
        let mut train = Train::new(dat.clone(), 0., v)?;
        train.step(Controls::default(), track);
        let resistance = 0.025 + 0.02;
        assert!((train.speed() - (v - STEP * (0.1 + v.signum() * resistance))).abs() < 1e-12);
    }
    Ok(())
}

#[test]
fn cant_spring_then_toppling() -> Result {
    let mut train = Train::new(spec()?, 0., 50.)?;
    let track = Track {
        axles: [Axle {
            cant: 0.12,
            radius: 90.,
            ..Default::default()
        }; 2],
        ..Default::default()
    };
    let mut disabled = Train::new(spec()?, 0., 50.)?;
    disabled.configure_roll(false, false);
    for _ in 0..180 {
        disabled.step(Controls::default(), track);
    }
    let roll = &disabled.cars()[0].roll;
    assert!(!roll.topples && !roll.derailed);
    assert!((roll.angle() - (0.12f64 / 1.435).atan()).abs() < 1e-12);
    train.step(Controls::default(), track);
    let car = &train.cars()[0];
    assert!(car.roll.topples);
    assert!((car.roll.angle() - ((0.12f64 / 1.435).atan() - STEP)).abs() < 1e-12);
    train.shake(openbve_formats::train::CarIndex(0), 2.);
    train.step(Controls::default(), track);
    assert!(train.cars()[0].roll.shaking > 0.);
    for _ in 0..180 {
        train.step(Controls::default(), track);
    }
    assert!(train.cars()[0].roll.derailed);
    Ok(())
}
