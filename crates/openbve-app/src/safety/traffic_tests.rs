use crate::safety::Safety;
use anyhow::{Context, Result};
use openbve_formats::route::Side;
use openbve_math::TrackDistance;
use openbve_plugin_host::Event;
use openbve_sim::{Controls, Train};
use openbve_sim::{Driver, World};
use std::{env, path::Path};

#[test]
fn scripted_occupant_updates_beacon_and_blocks_unprotected_contact() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/route.csv");
    let route = openbve_formats::route::parse_route(
        &path,
        "With Track\n0,.Pitch 0\n50,.Section 0;2;4\n100,.PreTrain 00.0000\n200,.PreTrain 00.0100\n400,.Pitch 0",
        1,
    )?;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(crate::demo_train()?, 0., 0.)?,
        Driver::Manual(Controls::default()),
    );
    let ahead = world.preceding(id).context("pretrain")?;
    assert!(ahead.speed_mps > 0.);
    assert_eq!(world.signals()[0].aspect_for(id), 0);
    world.collisions = true;
    world.seek(id, TrackDistance(ahead.rear - 0.01))?;
    world
        .train_mut(id)
        .context("player")?
        .set_benchmark_velocity(20.)?;
    world.tick()?;
    assert_eq!(world.contacts(), 1);
    assert!(world.train(id).context("player")?.speed() < 2.);
    Ok(())
}

#[test]
fn installed_moving_block_replay() -> Result<()> {
    replay_controller(false)?;
    replay_controller(true)
}

fn replay_controller(restricted: bool) -> Result<()> {
    use crate::safety::replay::{Command, actions};
    use openbve_sim::HZ;
    let (Some(path), Some(train)) = (
        env::var_os("MBVE_CBTC_ROUTE"),
        env::var_os("MBVE_CBTC_TRAIN"),
    ) else {
        return Ok(());
    };
    let route = openbve_formats::route::read_route(Path::new(&path), None, 1)?;
    let folder = Path::new(&train);
    let dat = openbve_formats::train::read_train_dat(&folder.join("train.dat"), None)?;
    let consist =
        openbve_formats::train::read_extensions_cfg(&folder.join("extensions.cfg"), None, &dat)?;
    let mut plugin = Safety::load(folder, &dat)?;
    let mut world = World::new(&route);
    world.collisions = true;
    let mut c = Controls::default();
    let id = world.add(
        Train::with_consist(dat, consist, 0., 0.)?,
        Driver::Manual(c),
    );
    let first = route
        .stations
        .iter()
        .position(|s| s.name == "LOW")
        .context("LOW")?;
    world.initialize_station(id, first)?;
    for b in world.drain_beacons() {
        plugin.beacon(b);
    }
    let mut minimum = f64::MAX;
    let mut peak = 0f64;
    let mut stopped = false;
    let mut locked = false;
    let mut blue = false;
    let mut prior = None;
    for tick in 0..120 * 420 {
        // Train.txt maps a guarded Insert (A1) press to forced RM.
        if restricted {
            match tick / u64::from(HZ) {
                73 if tick.is_multiple_of(u64::from(HZ)) => plugin.events.push(Event::KeyDown(1)),
                74 if tick.is_multiple_of(u64::from(HZ)) => plugin.events.push(Event::KeyUp(1)),
                _ => {}
            }
        }
        for command in actions(false, tick) {
            match command {
                Command::Key(key, down) => plugin.events.push(if down {
                    Event::KeyDown(key)
                } else {
                    Event::KeyUp(key)
                }),
                Command::Controls(v) => c = v,
                Command::Close => world
                    .train_mut(id)
                    .context("player")?
                    .doors
                    .close(Side::Both),
            }
        }
        let t = world.train(id).context("player")?;
        let pre = world.preceding(id).context("missing preceding vehicle")?;
        let gap = pre.rear - t.position();
        minimum = minimum.min(gap);
        peak = peak.max(t.speed());
        let now = world.time();
        plugin.observe(Some(pre));
        let controls = plugin.update(&route, id, t, world.signals(), c, now)?;
        let occupied = world
            .signals()
            .iter()
            .filter(|s| s.occupied && s.aspect_for(id) == 0)
            .count();
        if tick % 1200 == 0 {
            eprintln!(
                "CBTC t={now:.1} x={:.2} v={:.2} rear={:.2} ahead={:.2} gap={gap:.2} stop_blocks={occupied} power={} brake={} interlock={:?} contacts={}",
                t.position(),
                t.speed(),
                pre.rear,
                pre.speed_mps,
                controls.power,
                controls.brake,
                plugin.interlock,
                world.contacts()
            );
        }
        let position = t.position();
        let speed = t.speed();
        let aspect = world.signals()[0].aspect;
        if restricted && tick == 78 * u64::from(HZ) {
            plugin.unload()?;
            let signals = world.signals();
            eprintln!(
                "RM {now} Lo Wu={} next={}",
                signals[0].aspect, signals[1].aspect
            );
            assert!(blue);
            assert_eq!(signals[0].aspect, 0);
            assert_eq!(signals[1].aspect, 3);
            return Ok(());
        }
        if prior != Some(aspect) {
            eprintln!(
                "Lo Wu {now} player={} starter={aspect} overrides={}",
                position,
                plugin.wayside.len()
            );
            prior = Some(aspect);
        }
        blue |= aspect == 4 && position < 4628.;
        locked |= plugin.unlocked() == Side::None;
        if speed.abs() < 0.05 && peak > 10. && gap < 300. && pre.speed_mps == 0. && occupied > 0 {
            stopped = true;
            break;
        }
        world.train_mut(id).context("player")?.doors.unlocked = plugin.unlocked();
        world.set_driver(id, Driver::Manual(c));
        world.tick_with(|_, _, _, _| controls)?;
        world.apply_wayside(&plugin.wayside);
        for b in world.drain_beacons() {
            plugin.beacon(b);
        }
        if world.contacts() > 0 {
            break;
        }
    }
    eprintln!(
        "CBTC min={minimum:.3} peak={peak:.3} locked={locked} stopped={stopped} contacts={}",
        world.contacts()
    );
    plugin.unload()?;
    assert_eq!(world.contacts(), 0);
    assert!(blue);
    assert!(minimum > 0. && stopped && locked);
    let shs = route
        .stations
        .iter()
        .position(|s| s.name == "SHS")
        .context("SHS")?;
    world.jump(id, shs)?;
    let gap = world.preceding(id).context("departing service")?.rear
        - world.train(id).context("player")?.position();
    eprintln!("SHS jump time={} gap={gap:.3}", world.time());
    assert!(gap >= 0.);
    Ok(())
}

#[test]
fn run_interval_moves_a_real_consist_ahead_of_player() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/route.csv");
    let route = openbve_formats::route::parse_route(
        &path,
        "Route.RunInterval 120\nWith Track\n0,.Pitch 0\n100,.Sta A;00.0000;00.0030;0;R\n180,.Stop 1\n350,.Section 0;2;4\n1750,.Sta B;00.0300;00.0400;0;R\n1800,.Stop 1\n2000,.Pitch 0",
        1,
    )?;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(crate::demo_train()?, 0., 0.)?,
        Driver::Manual(Controls::default()),
    );
    world.initialize_station(id, 0)?;
    let leader = world.preceding(id).context("RunInterval")?;
    assert!(leader.rear > 180.);
    assert!(world.signals()[0].occupied);
    Ok(())
}

#[test]
fn door_interlock_blocks_f5_and_f6_in_both_directions() -> Result<()> {
    for (allowed, target) in [
        (Side::Left, [true, false]),
        (Side::Right, [false, true]),
        (Side::None, [false, false]),
        (Side::Both, [true, true]),
    ] {
        let mut t = Train::new(crate::demo_train()?, 0., 0.)?;
        t.doors.unlocked = allowed;
        for side in [Side::Left, Side::Right] {
            t.open_doors(side);
        }
        assert_eq!(t.doors.target(), target);
        t.doors.unlocked = Side::Both;
        t.open_doors(Side::Both);
        t.doors.unlocked = allowed;
        for side in [Side::Left, Side::Right] {
            t.doors.close(side);
        }
        assert_eq!(t.doors.target(), target.map(|b| !b));
    }
    Ok(())
}

#[test]
fn authored_controller_aspects_expire_without_changing_occupancy() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/route.csv");
    let route = openbve_formats::route::parse_route(
        &path,
        "With Track\n0,.Pitch 0\n50,.Section 0;1;3;4\n500,.Pitch 0",
        1,
    )?;
    let mut world = World::new(&route);
    world.add(
        Train::new(crate::demo_train()?, 100., 0.)?,
        Driver::Manual(Controls::default()),
    );
    for aspect in [4, 0, 1, 3] {
        world.apply_wayside(&[(0, aspect), (0, 2), (usize::MAX, 4)]);
        let signal = world.signals()[0];
        assert!(signal.occupied);
        assert_eq!(signal.aspect, aspect);
        assert_eq!(signal.block_aspect, 0);
    }
    world.tick()?;
    assert_eq!(world.signals()[0].aspect, 0);
    Ok(())
}
