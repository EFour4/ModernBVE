//! TrainManager/Car/CarBase.Uncouple and ProcessControls.Digital.cs.
use openbve_formats::{
    route::{Route, parse_route},
    train::{CarIndex, UncouplingBehaviour, parse_train_dat},
};
use openbve_sim::*;
use std::path::Path;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn route() -> Result<Route> {
    Ok(parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/uncouple.csv"),
        "With Track\n0,.Section 0;4\n120,.Section 0;4\n160,.Section 0;4\n180,.Beacon 1;0;0;123\n300,.Sta A;;;0;L\n320,.Stop -1\n500,.Section 0;4",
        1,
    )?)
}

fn train(driver: usize, behaviour: Option<UncouplingBehaviour>) -> Result<Train> {
    let mut dat = parse_train_dat(
        "OPENBVE\n#ACCELERATION\n3.6,3.6,36,72,2\n#PERFORMANCE\n3.6\n#BRAKE\n2\n#HANDLE\n0\n1\n8\n#CAR\n40\n2\n30\n2\n20\n1",
    )?;
    dat.cab.car = CarIndex(driver);
    let mut consist = dat.consist()?;
    for car in &mut consist.cars {
        car.coupler.can_uncouple = behaviour.is_some();
        if let Some(value) = behaviour {
            car.coupler.behaviour = value;
        }
    }
    Ok(Train::with_consist(dat, consist, 200., 10.)?)
}

#[test]
fn split_keeps_each_car_in_place_and_detached_group_brakes_independently() -> Result {
    let r = route()?;
    for end in [CouplerEnd::Front, CouplerEnd::Rear] {
        let mut world = World::new(&r);
        let original = train(2, Some(UncouplingBehaviour::EmergencyUncoupledConsist))?;
        let before: Vec<_> = (0..4).map(|i| original.render(CarIndex(i), 1.)).collect();
        let id = world.add(original, Driver::Manual(Controls::default()));
        let front = end == CouplerEnd::Front;
        let selected = CarIndex(if front { 2 } else { 1 });
        assert_eq!(
            world.uncouple(id, selected, end)?,
            CarIndex(usize::from(!front))
        );
        let active = world.train(id).ok_or("player")?;
        let (idle, brake) = world.detached(id).next().ok_or("detached cars")?;
        assert_eq!(active.cars().len(), 2);
        assert_eq!(idle.cars().len(), 2);
        assert!(brake.emergency);
        assert_eq!(active.has_driver_cab(), front);
        assert_eq!(active.specification().cab.car, CarIndex(0));
        for group in [active, idle] {
            assert!((group.length() - 40.3).abs() < 1e-8);
            for (i, car) in group.cars().iter().enumerate() {
                assert_eq!(group.render(CarIndex(i), 1.), before[car.source_index().0]);
            }
        }
        assert!(world.signals()[1].occupied && world.signals()[2].occupied);
        let mut calls = 0;
        for _ in 0..HZ * 2 {
            world.tick_with(|who, _, _, c| {
                assert_eq!(who, id);
                calls += 1;
                c
            })?;
        }
        assert_eq!(calls, 2 * HZ);
        let active = world.train(id).ok_or("player")?;
        let (idle, _) = world.detached(id).next().ok_or("static cars")?;
        assert!(idle.speed() < active.speed());
        assert!(
            idle.cars()[0].brake.pressures().cylinder > active.cars()[0].brake.pressures().cylinder
        );
        // Resetting the lead receiver must not fire a false reverse beacon.
        assert_eq!(world.drain_beacons().count(), 0);
        let detached = idle_position(&world, id)?;
        world.jump(id, 0)?;
        let active = world.train(id).ok_or("player")?;
        assert_eq!(
            active.render(CarIndex(0), 1.).ok_or("lead")?.position.0,
            310.
        );
        assert_eq!(idle_position(&world, id)?, detached);
    }
    Ok(())
}

fn idle_position(world: &World<'_>, id: TrainId) -> Result<f64> {
    Ok(world.detached(id).next().ok_or("static cars")?.0.position())
}

#[test]
fn fixed_and_outside_couplers_have_no_side_effects() -> Result {
    let r = route()?;
    let mut world = World::new(&r);
    let id = world.add(train(0, None)?, Driver::Manual(Controls::default()));
    for (index, end, expected) in [
        (0, CouplerEnd::Front, UncoupleError::EndOfTrain),
        (3, CouplerEnd::Rear, UncoupleError::EndOfTrain),
        (1, CouplerEnd::Front, UncoupleError::Fixed),
        (1, CouplerEnd::Rear, UncoupleError::Fixed),
        (usize::MAX, CouplerEnd::Rear, UncoupleError::EndOfTrain),
    ] {
        assert_eq!(world.uncouple(id, CarIndex(index), end), Err(expected));
    }
    assert_eq!(world.train(id).ok_or("player")?.cars().len(), 4);
    assert_eq!(world.detached(id).count(), 0);
    Ok(())
}

#[test]
fn uncoupling_behaviour_applies_to_the_right_handles() -> Result {
    use UncouplingBehaviour::*;
    let r = route()?;
    for (behaviour, player_emergency, retained_brake, detached_emergency) in [
        (Emergency, true, 3, true),
        (EmergencyPlayer, true, 3, false),
        (EmergencyUncoupledConsist, false, 3, true),
        (ReleasedUncoupledConsist, false, 3, false),
        (Released, false, 0, false),
    ] {
        let mut world = World::new(&r);
        let id = world.add(
            train(0, Some(behaviour))?,
            Driver::Manual(Controls {
                brake: 3,
                ..Default::default()
            }),
        );
        world.uncouple(id, CarIndex(0), CouplerEnd::Rear)?;
        let Some(Driver::Manual(player)) = world.driver(id) else {
            return Err("driver missing".into());
        };
        assert_eq!(
            (player.emergency, player.brake),
            (player_emergency, retained_brake)
        );
        let (_, detached) = world.detached(id).next().ok_or("static cars")?;
        assert_eq!(detached.emergency, detached_emergency);
        assert_eq!(
            detached.brake,
            if behaviour == EmergencyPlayer { 3 } else { 0 }
        );
    }
    Ok(())
}
