use openbve_formats::{
    route::{Route, Side, parse_route},
    train::{CarIndex, parse_train_dat},
};
use openbve_sim::*;
use std::{path::Path, time::Duration};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
fn route(csv: &str) -> Result<Route> {
    Ok(parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/runtime.csv"),
        csv,
        1,
    )?)
}
fn train(x: f64, v: f64) -> Result<Train> {
    let dat = parse_train_dat(
        "OPENBVE\n#ACCELERATION\n3.6,3.6,36,72,2\n#PERFORMANCE\n3.6\n#BRAKE\n2\n#HANDLE\n0\n1\n8\n#CAR\n40\n1\n30\n0\n20\n1",
    )?;
    Ok(Train::new(dat, x, v)?)
}

#[test]
fn boarding_sway_requires_enabled_open_side_and_resets_on_jump() -> Result {
    let mut r = route("With Track\n0,.Sta A;;;0;L\n50,.Stop -1\n100,.Sta B;;;0;R\n150,.Stop 1")?;
    for station in &mut r.stations {
        station.dwell = 30.;
        // Reach a probability of one per tick to exercise both door choices.
        station.passenger_ratio = 0.5 / STEP;
    }
    for enabled in [false, true] {
        let mut w = World::new(&r);
        let mut t = train(0., 0.)?;
        t.configure_loading_sway(enabled);
        let id = w.add(t, Driver::Manual(Controls::default()));
        for (i, direction) in [(0, -1.), (1, 1.)] {
            w.jump(id, i)?;
            let sway = |w: &World<'_>| {
                w.train(id)
                    .and_then(|t| t.render(CarIndex(0), 1.))
                    .map(|r| r.suspension_roll)
            };
            assert_eq!(sway(&w), Some(0.));
            for _ in 0..HZ {
                w.tick()?;
            }
            assert_eq!(sway(&w), Some(0.));
            for _ in 0..HZ {
                w.tick()?;
            }
            let value = sway(&w).ok_or("missing driver car")?;
            if enabled {
                assert!(direction * value > 0.);
            } else {
                assert_eq!(value, 0.);
            }
        }
    }
    Ok(())
}

#[test]
fn destinations_follow_receiver_in_both_directions_and_respect_trigger_once() -> Result {
    let r = route(
        "Train.Destination 5\nWith Track\n0,.Sta A;;;0;L\n20,.Stop -1\n30,.Destination 1;-1;6;2;1\n40,.Destination -1;-1;42;43\n50,.Sta B;;;0;R\n60,.Stop 1\n70,.Destination 0;-1;7;4\n80,.Destination 0;-1;-1;-1\n90,.Sta C;;;0;L\n100,.Stop -1",
    )?;
    let mut w = World::new(&r);
    let id = w.add(train(0., 0.)?, Driver::Manual(Controls::default()));
    assert_eq!(w.destination(id), Some(5));
    for (station, expected) in [(1, 6), (2, 7), (0, 4), (1, 4)] {
        w.jump(id, station)?;
        assert_eq!(w.destination(id), Some(expected));
    }
    let other = w.add(train(50., 0.)?, Driver::Automatic);
    assert_eq!(w.destination(other), Some(42));
    assert_eq!(w.destination(id), Some(4));
    assert_eq!(route("With Track\n0,.Pitch 0")?.settings.destination, -1);
    Ok(())
}

#[test]
fn jump_repositions_interpolation_doors_clock_and_replays_receiver_events() -> Result {
    let mut r = route(
        "With Track\n0,.Sta A;;;0;L\n25,.Stop -1\n30,.Section 0;4\n40,.Tr 4;0;41\n60,.Tr 4;0;62,.Adhesion 75\n70,.Sta B;;;0;R\n85,.Stop 1;5;5;1\n90,.Stop 1;5;5;8\n100,.Section 0;4",
    )?;
    r.stations[0].arrival = Some(100.);
    r.stations[1].departure = Some(220.);
    r.stations[1].dwell = 10.;
    let mut w = World::new(&r);
    let id = w.add(
        train(0., 11.)?,
        Driver::Manual(Controls {
            power: 1,
            ..Default::default()
        }),
    );
    let controls = w.initialize_station(id, 0)?;
    assert_eq!((controls.power, controls.brake), (0, 2));
    assert_eq!(w.time(), 100.);
    w.tick()?;
    assert_eq!(w.score(id).ok_or("score")?.current, 0);
    let t = w.train(id).ok_or("train")?;
    assert!(t.doors.fraction()[0] > 0.);
    w.jump(id, 1)?;
    let t = w.train(id).ok_or("train")?;
    assert_eq!((w.time(), t.position(), t.speed()), (210., 85., 0.));
    assert_eq!(t.cars()[0].track().axles[0].adhesion, 0.75);
    assert_eq!(t.station(), StationState::Approaching);
    assert_eq!(w.render(id, CarIndex(0)).ok_or("car")?.position.0, 75.);
    assert!(w.signals()[0].occupied);
    assert_eq!(
        w.drain_beacons().map(|b| b.data).collect::<Vec<_>>(),
        [41, 62]
    );
    w.tick()?;
    let t = w.train(id).ok_or("train")?;
    assert!(t.doors.fraction()[1] > 0.);
    w.jump(id, 0)?;
    assert_eq!(
        w.drain_beacons().map(|b| b.data).collect::<Vec<_>>(),
        [62, 41]
    );
    w.jump(id, 1)?;
    assert!(w.jump(id, 2).is_err());
    assert_eq!(
        w.drain_beacons().map(|b| b.data).collect::<Vec<_>>(),
        [41, 62]
    );
    assert_eq!(w.score(id).ok_or("score")?.current, 0);
    Ok(())
}

#[test]
fn score_awards_arrival_time_and_marker_once_and_excludes_start() -> Result {
    let mut r = route(
        "With Track\n0,.Sta A;;;0;L\n50,.Stop -1\n150,.Sta B;;;0;R\n170,.Stop 1\n200,.Sta C;;;0;L\n225,.Stop -1",
    )?;
    r.stations[1].arrival = Some(2.);
    let mut w = World::new(&r);
    let id = w.add(train(170., 0.)?, Driver::Manual(Controls::default()));
    w.advance(Duration::from_secs(1))?;
    let score = w.score(id).ok_or("score")?;
    assert_eq!((score.current, score.maximum), (130, 200));
    assert_eq!(score.rating(), 0.65);
    assert_eq!(score.stops.len(), 1);
    // The first tick clears missed station A, the next reaches B.
    assert_eq!(score.stops[0].arrival_delta, Some(STEP - 2.));
    assert_eq!(score.stops[0].offset, 0.);
    assert_eq!(score.black_box.len(), 1);
    assert_eq!(score.black_box[0].position.0, 160.);
    assert_eq!(
        score.events.iter().map(|e| e.points).collect::<Vec<_>>(),
        [100, 15, 15]
    );
    w.jump(id, 0)?;
    w.tick()?;
    assert_eq!(w.score(id).ok_or("score")?.current, 130);
    Ok(())
}

#[test]
fn black_box_logs_driver_changes_and_safety_overrides_independently() -> Result {
    let route = route("With Track\n0,.Limit 18\n25,.Limit 120\n200,.Pitch 0")?;
    let mut world = World::new(&route);
    let id = world.add(train(0., 13.)?, Driver::Manual(Controls::default()));
    world.tick()?;
    world.set_driver(
        id,
        Driver::Manual(Controls {
            power: 1,
            ..Default::default()
        }),
    );
    world.tick_with(|_, _, _, _| Controls {
        brake: 2,
        ..Default::default()
    })?;
    world.advance(Duration::from_secs(4))?;
    let s = world.score(id).ok_or("score")?;
    assert_eq!(s.black_box.len(), 6);
    assert_eq!(s.black_box[1].time, STEP);
    assert_eq!(s.black_box[1].driver.power, 1);
    assert_eq!(s.black_box[1].safety.brake, 2);
    assert_eq!(s.black_box[2].time, 1.);
    assert!(
        s.events
            .iter()
            .any(|e| e.kind == ScoreKind::Overspeed && e.points < 0)
    );
    assert_eq!(s.rating(), 0.);
    Ok(())
}

#[test]
fn manual_door_close_records_offset_and_early_departure_delta() -> Result {
    let mut r =
        route("With Track\n0,.Sta A;;;0;L\n100,.Stop -1;5;5\n150,.Sta B;;;0;R\n200,.Stop 1")?;
    r.stations[0].arrival = Some(3.);
    r.stations[0].departure = Some(40.);
    let mut dat = train(0., 0.)?.specification().clone();
    dat.devices.close = openbve_formats::train::DoorMode::Manual;
    let mut w = World::new(&r);
    let id = w.add(
        Train::new(dat, 98.5, 0.)?,
        Driver::Manual(Controls::default()),
    );
    w.advance(Duration::from_secs(2))?;
    w.train_mut(id).ok_or("train")?.doors.close(Side::Both);
    w.advance(Duration::from_secs(2))?;
    let score = w.score(id).ok_or("score")?;
    assert_eq!(score.stops[0].offset, 1.5);
    assert_eq!(score.stops[0].arrival_delta, Some(-3.));
    let d = score.stops[0].departure_delta.ok_or("departure")?;
    assert!((-37. ..-36.).contains(&d));
    assert_eq!(score.events[0].kind, ScoreKind::PrematureDeparture);
    assert_eq!(score.events[0].points, (d * 1.5).ceil() as i32);
    Ok(())
}

#[test]
fn red_signal_penalty_does_not_repeat_while_occupying_the_section() -> Result {
    let r = route("With Track\n0,.Section 0;4\n100,.Section 0;4\n200,.Section 0;4")?;
    let mut w = World::new(&r);
    let id = w.add(train(99.95, 10.)?, Driver::Manual(Controls::default()));
    w.add(train(180., 0.)?, Driver::Manual(Controls::default()));
    w.advance(Duration::from_secs(1))?;
    let score = w.score(id).ok_or("score")?;
    assert_eq!(score.events.len(), 1);
    assert_eq!(score.events[0].kind, ScoreKind::PassedRedSignal);
    assert_eq!(score.current, -100);
    Ok(())
}

#[test]
fn unapproved_door_open_penalty_is_charged_once_on_release() -> Result {
    let route = route("With Track\n0,.Limit 120\n200,.Pitch 0")?;
    let mut world = World::new(&route);
    let mut t = train(50., 0.)?;
    t.open_doors(Side::Right);
    let id = world.add(t, Driver::Manual(Controls::default()));
    world.advance(Duration::from_secs(2))?;
    assert!(world.score(id).ok_or("score")?.events.is_empty());
    world.train_mut(id).ok_or("train")?.doors.close(Side::Both);
    world.advance(Duration::from_secs(2))?;
    let score = world.score(id).ok_or("score")?;
    assert_eq!(score.events.len(), 1);
    assert_eq!(score.events[0].kind, ScoreKind::DoorsOpened);
    assert_eq!(score.current, -8);
    Ok(())
}
#[test]
fn tick_partition_and_high_refresh_interpolation() -> Result {
    let r = route("With Track\n0,.Pitch 10,.Adhesion 75\n200,.Pitch 0")?;
    let make = || -> Result<_> {
        let mut w = World::new(&r);
        w.add(train(100., 20.)?, Driver::Manual(Controls::default()));
        Ok(w)
    };
    let mut a = make()?;
    let mut b = make()?;
    a.advance(Duration::from_secs(1))?;
    for _ in 0..250 {
        b.advance(Duration::from_millis(4))?;
    }
    let id = TrainId(0);
    assert_eq!(a.ticks(), 120);
    assert_eq!(
        a.train(id).map(Train::position),
        b.train(id).map(Train::position)
    );
    let t = a.train(id).ok_or("train")?;
    assert!(t.speed() < 19.9);
    assert_eq!(t.cars()[0].track().axles[0].adhesion, 0.75);
    let before = t.render(CarIndex(0), 0.).ok_or("car")?;
    let after = t.render(CarIndex(0), 1.).ok_or("car")?;
    a.advance(Duration::from_nanos(4_166_667))?;
    let sample = a.render(id, CarIndex(0)).ok_or("sample")?;
    assert!((sample.position.0 - (after.position.0 + before.position.0) / 2.).abs() < 1e-7);
    assert_eq!(a.ticks(), 120);
    Ok(())
}

#[test]
fn multicar_stop_selection_and_beacon_receiver_are_independent_of_driver() -> Result {
    let r = route(
        "With Track\n0,.Sta A;;;0;R\n25,.Beacon 12;0;0;06500060,.Beacon 13;0;0;27,.Beacon 14;0;0;16021653\n40,.Stop 0;1;2;4\n50,.Stop 0;3;4;8\n55,.Stop 0\n70,.Section 0;4",
    )?;
    for (cars, position, backward, forward) in
        [(4, 40., 1., 2.), (8, 50., 3., 4.), (10, 55., 5., 5.)]
    {
        let mut dat = train(0., 0.)?.specification().clone();
        dat.car.trailers = cars - 1;
        dat.cab.car = CarIndex(2);
        let mut consist = dat.consist()?;
        consist.cars[0].beacon_receiver -= 2.;
        let t = Train::with_consist(dat, consist, 26.8, 12.)?;
        let stop = t.station_stop(&r.stations[0]).ok_or("stop")?;
        assert_eq!(
            (stop.position.0, stop.backward, stop.forward),
            (position, backward, forward)
        );
        let mut w = World::new(&r);
        w.add(t, Driver::Manual(Controls::default()));
        w.tick()?;
        assert_eq!(w.drain_beacons().count(), 0);
        w.tick()?;
        w.tick()?;
        let beacons: Vec<_> = w.drain_beacons().map(|b| (b.kind, b.data)).collect();
        assert_eq!(beacons, [(12, 6500060), (13, 27), (14, 16021653)]);
    }
    Ok(())
}

#[test]
fn fixed_coupler_position_corrections_do_not_skip_a_beacon_at_crawl_speed() -> Result {
    let r = route("With Track\n0,.Sta A;;;0;R\n25,.Beacon 14;0;0;10002\n50,.Stop 0")?;
    let mut dat = train(0., 0.)?.specification().clone();
    dat.car.trailers = 7;
    dat.performance.rolling_resistance = 0.;
    dat.performance.drag = 0.;
    let mut consist = dat.consist()?;
    for car in &mut consist.cars {
        car.coupler.distances = [0.3, 0.3];
    }
    let t = Train::with_consist(dat, consist, 24.99901, 0.003)?;
    let mut w = World::new(&r);
    w.add(t, Driver::Manual(Controls::default()));
    for _ in 0..39 {
        w.tick()?;
    }
    assert_eq!(w.drain_beacons().count(), 0);
    w.tick()?;
    assert_eq!(w.drain_beacons().count(), 1);
    Ok(())
}

#[test]
fn occupied_sections_propagate_and_beacon_fires_once() -> Result {
    let r = route(
        "With Track\n0,.Section 0;1;2;4\n40,.Tr 3;1;91\n100,.SectionS 0;2;4\n200,.Section 0;2;4\n300,.Section 0;4",
    )?;
    let mut w = World::new(&r);
    let id = w.add(train(39.9, 20.)?, Driver::Manual(Controls::default()));
    w.add(train(250., 0.)?, Driver::Manual(Controls::default()));
    w.tick()?;
    assert_eq!(
        w.signals().iter().map(|s| s.aspect).collect::<Vec<_>>(),
        [0, 2, 0, 4]
    );
    w.tick()?;
    let events = w.drain_beacons().collect::<Vec<_>>();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].train, id);
    assert_eq!(
        (
            events[0].kind,
            events[0].data,
            events[0].section,
            events[0].aspect
        ),
        (3, 91, 3, Some(0))
    );
    Ok(())
}

#[test]
fn door_lock_side_tolerance_dwell_and_traction_cutoff() -> Result {
    let mut r = route(
        "With Track\n0,.Sta A;;;0;L\n50,.Stop -1;3;4\n100,.Section 0;4\n150,.Sta End;;;0;L\n170,.Stop -1",
    )?;
    r.stations[0].dwell = 4.;
    let mut w = World::new(&r);
    let mut t = train(48., 0.)?;
    t.doors.unlocked = Side::Right;
    let id = w.add(t, Driver::Manual(Controls::default()));
    w.tick()?;
    let t = w.train_mut(id).ok_or("train")?;
    assert_eq!(t.station(), StationState::Approaching);
    t.doors.unlocked = Side::Left;
    w.set_driver(
        id,
        Driver::Manual(Controls {
            power: 1,
            ..Default::default()
        }),
    );
    w.advance(Duration::from_secs(2))?;
    let t = w.train(id).ok_or("train")?;
    assert_eq!(t.doors.fraction(), [1., 0.]);
    assert_eq!(t.speed(), 0.);
    assert!(matches!(t.station(), StationState::Boarding { .. }));
    w.advance(Duration::from_secs(3))?;
    let t = w.train(id).ok_or("train")?;
    assert!(t.doors.secured());
    assert_eq!(t.station(), StationState::Completed(0));
    assert!(t.speed() > 0.);
    Ok(())
}

#[test]
fn automatic_train_stops_boards_and_departs() -> Result {
    let mut r = route(
        "With Track\n0,.Limit 54\n100,.Sta A;;;0;R\n180,.Stop 1;5;5\n500,.Section 0;4\n2000,.Sta End;;;0;R\n2050,.Stop 1",
    )?;
    r.stations[0].dwell = 5.;
    let mut w = World::new(&r);
    let id = w.add(train(0., 0.)?, Driver::Automatic);
    let mut boarding = false;
    for _ in 0..90 {
        w.advance(Duration::from_secs(1))?;
        let train = w.train(id).ok_or("train")?;
        if train.doors.fraction()[1] > 0. {
            assert!((train.position() - 180.).abs() < 5.);
            assert!(train.speed().abs() < 0.03);
            boarding = true;
        }
    }
    let t = w.train(id).ok_or("train")?;
    assert!(
        boarding,
        "{:?}, {} {}",
        t.station(),
        t.position(),
        t.speed()
    );
    assert_eq!(t.station(), StationState::Completed(0));
    assert!(t.position() > 220.);
    Ok(())
}

#[test]
fn ai_waits_for_rear_of_leading_train_to_clear_red() -> Result {
    let r =
        route("With Track\n0,.Section 0;2;4\n150,.Section 0;2;4\n250,.Section 0;4\n500,.Limit 40")?;
    let mut w = World::new(&r);
    let follower = w.add(train(0., 8.)?, Driver::Automatic);
    let lead = w.add(train(260., 0.)?, Driver::Manual(Controls::default()));
    w.advance(Duration::from_secs(40))?;
    let t = w.train(follower).ok_or("follower")?;
    assert!(
        t.position() < 150. && t.speed().abs() < 0.05,
        "{} {}",
        t.position(),
        t.speed()
    );
    w.set_driver(
        lead,
        Driver::Manual(Controls {
            power: 1,
            ..Default::default()
        }),
    );
    w.advance(Duration::from_secs(30))?;
    assert!(w.train(follower).ok_or("follower")?.position() > 150.);
    Ok(())
}

#[test]
fn cab_signal_excludes_own_occupancy_and_minus_one_finds_red() -> Result {
    let r = route(
        "With Track\n0,.Section 0;2;4\n40,.Beacon 8;-1;0;17,.Beacon 9;-1;-1;19\n100,.Section 0;2;4\n200,.Section 0;4",
    )?;
    let mut w = World::new(&r);
    let id = w.add(train(39.9, 20.)?, Driver::Manual(Controls::default()));
    w.add(train(250., 0.)?, Driver::Manual(Controls::default()));
    w.tick()?;
    assert_eq!(w.signals()[0].aspect, 0);
    assert_eq!(w.signals()[0].aspect_for(id), 4);
    let events = w.drain_beacons().collect::<Vec<_>>();
    assert_eq!(events.len(), 2);
    assert_eq!((events[0].section, events[0].aspect), (1, Some(4)));
    assert_eq!((events[1].section, events[1].aspect), (3, Some(0)));
    Ok(())
}

#[test]
fn reverse_crossing_includes_new_endpoint_once() -> Result {
    let r = route("With Track\n0,.Section 0;4\n40,.Beacon 8;-1;0;17\n100,.Section 0;4")?;
    let mut w = World::new(&r);
    w.add(train(40.125, -15.)?, Driver::Manual(Controls::default()));
    w.tick()?;
    assert_eq!(w.drain_beacons().count(), 1);
    w.tick()?;
    assert_eq!(w.drain_beacons().count(), 0);
    Ok(())
}

#[test]
fn permissive_section_requires_manual_clearance() -> Result {
    let r = route("With Track\n0,.Section 0;2;4\n100,.SectionP 0;4\n200,.Section 0;4")?;
    let mut w = World::new(&r);
    w.add(train(50., 0.)?, Driver::Manual(Controls::default()));
    assert_eq!(w.signals()[1].aspect, 0);
    w.grant_permission(2);
    assert_eq!(w.signals()[1].aspect, 4);
    Ok(())
}
