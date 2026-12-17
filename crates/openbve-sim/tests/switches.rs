//! RouteManager2/Tracks/Switch and Events/Switch, CSV/RW switch installation.
use openbve_formats::{
    route::{RailId, Route, parse_route},
    train::parse_train_dat,
};
use openbve_sim::{Controls, Driver, Train, World};
use std::path::Path;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn route(csv: &str) -> Result<Route> {
    Ok(parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/turnout.csv"),
        csv,
        1,
    )?)
}

const SIDING: &str = "With Track
0,.Accuracy 0
25,.RailStart 1;0;0,.RailAdhesion 1;70,.Switch 0;1;1;true;West;Main;Loop
50,.Rail 1;4;0.5,.Sta Yard;;;0;L
75,.Rail 1;4;0.5,.Stop -1;5;5;1
80,.RailStop 1;-1;5;5;1
100,.Rail 1;4;0.5
125,.RailEnd 1;0;0,.SwitchT 0;1;1;false;East;Main;Loop
200,.Limit 80";

fn player(front: f64, speed: f64) -> Result<Train> {
    let dat =
        parse_train_dat("OPENBVE\n#ACCELERATION\n3.6,3.6,36,72,2\n#CAR\n40\n1\n30\n0\n20\n1")?;
    Ok(Train::new(dat, front, speed)?)
}

#[test]
fn selectable_points_route_both_physics_and_render_sampling() -> Result {
    let r = route(SIDING)?;
    let mut world = World::new(&r);
    assert_eq!(world.switches().len(), 2);
    assert_eq!(world.switches()[0].name, "West");
    assert_eq!(world.switches()[1].tracks, ["Main", "Loop"]);
    assert!(world.switches()[1].trailing);
    assert_eq!(world.rail_at(24.99), RailId(0));
    assert_eq!(world.rail_at(25.), RailId(1));
    assert_eq!(world.rail_at(125.), RailId(0));
    assert!(!world.toggle_switch(999));
    assert!(world.toggle_switch(0));
    assert_eq!(world.rail_at(60.), RailId(0));
    assert!(world.toggle_switch(0));
    let f = world
        .track_at(50.)
        .follow(openbve_math::TrackDistance(50.), false)?;
    assert!((f.position.0.x - 4.).abs() < 1e-10);
    assert!((f.position.0.y - 0.5).abs() < 1e-10);
    let id = world.add(player(35., 0.)?, Driver::Manual(Controls::default()));
    world.tick()?;
    let car = &world.train(id).ok_or("train")?.cars()[0];
    let [front, rear] = car.track().axles;
    assert!(front.direction_y > 0. && rear.direction_y == 0.);
    assert!((front.adhesion - 0.7).abs() < 1e-12);
    assert_eq!(rear.adhesion, 1.);
    assert_eq!(
        world
            .train(id)
            .ok_or("train")?
            .station_stop(&r.stations[0])
            .ok_or("stop")?
            .position
            .0,
        80.
    );
    // Changing the points after an axle crossed cannot teleport it.
    assert!(world.toggle_switch(0));
    world.tick()?;
    assert_eq!(world.rail_at(30.), RailId(1));
    assert!(
        (world.train(id).ok_or("train")?.cars()[0].track().axles[0].adhesion - 0.7).abs() < 1e-12
    );
    Ok(())
}

#[test]
fn automatic_driver_obeys_the_selected_rail_limit() -> Result {
    let r = route(
        "With Track\n0,.RailStart 1;0;0,.Switch 0;1;0\n25,.Rail 1;3;0,.Limit 90,.RailLimit 1;10\n150,.Limit 90",
    )?;
    for diverging in [false, true] {
        let mut w = World::new(&r);
        if diverging {
            assert!(w.toggle_switch(0));
        }
        w.add(player(60., 10.)?, Driver::Automatic);
        let mut command = Controls::default();
        w.tick_with(|_, _, _, c| {
            command = c;
            c
        })?;
        assert_eq!(command.brake > 0, diverging);
        assert_eq!(command.power > 0, !diverging);
    }
    Ok(())
}

#[test]
fn fixed_player_path_and_unconnected_points() -> Result {
    let r = route(
        "With Track\n0,.RailStart 1;0;0,.RailStart 2;2;0\n25,.PlayerPath 0;1;Depot\n50,.Switch 2;0;2\n75,.PlayerPath 1;0\n100,.Limit 80",
    )?;
    let mut world = World::new(&r);
    assert!(!world.toggle_switch(0));
    assert_eq!(world.switches()[0].name, "Depot");
    assert_eq!(world.rail_at(60.), RailId(1));
    assert_eq!(world.rail_at(80.), RailId(0));
    Ok(())
}

#[test]
fn trailing_run_through_respects_derailment_option_and_resets_on_toggle() -> Result {
    let r = route(SIDING)?;
    for enabled in [false, true] {
        let mut world = World::new(&r);
        let mut train = player(124., 10.)?;
        train.configure_roll(false, enabled);
        let id = world.add(train, Driver::Manual(Controls::default()));
        assert!(world.toggle_switch(1));
        for _ in 0..90 {
            world.tick()?;
        }
        assert!(world.switches()[1].run_through);
        let car = &world.train(id).ok_or("train")?.cars()[0];
        assert_eq!(car.roll.derailed, enabled);
        assert_eq!(car.track().axles[0].adhesion, 1.);
        assert!(world.toggle_switch(1));
        assert!(!world.switches()[1].run_through);
    }
    Ok(())
}

#[test]
fn csv_switch_slots_validate_rail_indices_and_keep_last_setting() -> Result {
    let route = route(
        "With Track\n0,.RailStart 1;0;0,.Switch 0;1;1\n12,.Switch 0;1;-2;invalid;Final\n25,.Switch 0;bad,.PlayerPath -1;0\n50,.SwitchT 0;1;5;true;East;Main;Siding\n100,.Limit 80",
    )?;
    let world = World::new(&route);
    let [west, east] = world.switches() else {
        return Err("wrong number of switches".into());
    };
    assert_eq!(west.name, "Final");
    assert_eq!(west.position, 0.);
    assert_eq!(west.selected, RailId(0));
    // The C# constructor defaults to the first entry in availableTracks.
    // ApplyRouteData builds this array in reverse order for SwitchT.
    assert_eq!(east.selected, RailId(1));
    assert_eq!(route.warnings.len(), 4);
    Ok(())
}

#[test]
fn reverse_traversal_selects_from_trailing_points() -> Result {
    let r = route(SIDING)?;
    let mut world = World::new(&r);
    let id = world.add(player(150., -10.)?, Driver::Manual(Controls::default()));
    for _ in 0..180 {
        world.tick()?;
    }
    let car = &world.train(id).ok_or("train")?.cars()[0];
    assert!((car.track().axles[1].adhesion - 0.7).abs() < 1e-12);
    assert!(!world.switches()[1].run_through);
    Ok(())
}
