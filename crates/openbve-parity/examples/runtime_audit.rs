//! Run with cargo run -p openbve-parity --example runtime_audit [-- --strict].
//! Expected values are derived from the C# source. No original content required.
#![forbid(unsafe_code)]
use openbve_formats::{
    cab::{SoundGroup, read_sound_cfg},
    route::{Event, StationType, parse_route},
    train::{CarIndex, DoorMode, TrainDat, read_train_dat},
};
use openbve_sim::{Controls, Driver, StationState, Train, World};
use std::{
    error::Error,
    fmt::Debug,
    path::{Path, PathBuf},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Default)]
struct Audit {
    checks: usize,
    differences: usize,
}

impl Audit {
    fn check<T: PartialEq + Debug>(&mut self, label: &str, expected: T, actual: T) {
        self.checks += 1;
        if actual == expected {
            println!("MATCH {label} {actual:?}");
        } else {
            println!("DIFF  {label} expected {expected:?}, observed {actual:?}");
            self.differences += 1;
        }
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn train() -> Result<TrainDat> {
    Ok(read_train_dat(&fixtures().join("train/train.dat"), None)?)
}

// TrainXmlParser.CarNode.cs:58-138 reads car properties independently of Object.
// TrainXmlParser.cs:85-98 attaches a coupler to the preceding car.
fn consist(audit: &mut Audit) -> Result<()> {
    let dir = fixtures().join("train");
    let dat = train()?;
    let mut model = dat.consist()?;
    model.apply_train_xml(&dir.join("audit.xml"), dat.cab.car)?;
    let body = dir.join("front.b3d").canonicalize()?;
    let linked = dir.join("cars/instruments.animated").canonicalize()?;
    let [first, second, driver, reversed, last] = model.cars.as_slice() else {
        return Err("fixture requires five cars".into());
    };
    let loaded = |path: &Option<PathBuf>| path.as_ref() == Some(&body);
    audit.check("body model", true, loaded(&first.body.object));
    audit.check("front axle only", 7.25, first.body.axles[1]);
    audit.check("axles without body", [-6., 8.], second.body.axles);
    // TrainXmlParser.CarNode.cs:341-384 replaces the train.dat traction model.
    audit.check(
        "motor car assignment",
        [true, false],
        [first.motor, second.motor],
    );
    audit.check("empty mass (kg)", 32001., first.mass);
    audit.check("visible from interior", true, first.visible_from_interior);
    audit.check("loading sway", false, first.loading_sway);
    audit.check("front bogie model", true, loaded(&first.front_bogie.object));
    audit.check("rear bogie model", true, loaded(&first.rear_bogie.object));
    audit.check(
        "bogie axle pair",
        [1.25, -1.25],
        [first.front_bogie.axles[1], first.rear_bogie.axles[0]],
    );
    audit.check("coupler distances", [0.25, 0.35], first.coupler.distances);
    audit.check("coupler model", true, loaded(&first.coupler.object));
    audit.check("linked driver model", true, loaded(&driver.body.object));
    audit.check(
        "linked interior",
        true,
        model.driver_view.animated.as_ref() == Some(&linked),
    );
    audit.check("reversed axles", [-6., 5.], reversed.body.axles);
    audit.check(
        "length and receiver",
        [19., 9.5],
        [last.length, last.beacon_receiver],
    );
    Ok(())
}

// SoundCfg.Base.cs:20-41 and SoundCfg.Xml.cs:61-70,263-273,330-331.
// Inspect the ordinary sound bank used by app/sound.rs, before PCM decoding.
fn audio(audit: &mut Audit) -> Result<()> {
    let root = fixtures().join("train/audio-priority");
    let sound = r"..\..\animated\click.wav";
    if !root.join(sound.replace('\\', "/")).is_file() {
        return Err("missing audio fixture".into());
    }
    let bank = read_sound_cfg(&root, None)?;
    for (group, index) in [
        (SoundGroup::Run, "5"),
        (SoundGroup::Motor, "3"),
        (SoundGroup::Ats, "4"),
    ] {
        let file = bank.file(group, index).map(|path| path.replace('\\', "/"));
        audit.check(
            &format!("XML {group:?} slot {index}"),
            Some("../../animated/click.wav"),
            file.as_deref(),
        );
    }
    audit.check(
        "CFG-only slot with valid XML",
        false,
        bank.file(SoundGroup::Run, "7").is_some(),
    );
    Ok(())
}

// Track.cs:1183-1209, TrainManager/Train/Station.cs:472-502.
// Use a stopped, braked player with working left doors, then wait beyond dwell.
fn departure(code: &str, kind: StationType) -> Result<f64> {
    let csv = format!(
        "With Track,0,.Sta First;;;;L,10,.Stop 0,50,.Sta Origin;0;{code};0;L;;;;10,100,.Stop 0,250,.Sta Next;;;;L,300,.Stop 0,450,.Sta Last;;;;L,500,.Stop 0,600"
    );
    let route = parse_route(&fixtures().join("route/runtime.csv"), &csv, 42)?;
    if route.stations.len() != 4 || route.stations[1].kind != kind {
        return Err(format!("invalid departure fixture for {kind:?}").into());
    }
    let mut dat = train()?;
    dat.devices.open = DoorMode::Automatic;
    dat.devices.close = DoorMode::Automatic;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(dat, 100., 0.)?,
        Driver::Manual(Controls::default()),
    );
    world.initialize_station(id, 1)?;
    world.tick()?;
    let get = |world: &World<'_>| {
        world
            .train(id)
            .map(|t| (t.station(), t.position()))
            .ok_or("train missing")
    };
    let (
        StationState::Boarding {
            station: 1,
            departure,
        },
        start,
    ) = get(&world)?
    else {
        return Err("fixture did not reach boarding".into());
    };
    if (start - 100.).abs() > 1e-5 || !departure.is_finite() || !(10.0..=30.0).contains(&departure)
    {
        return Err("invalid departure time".into());
    }
    for _ in 0..4000 {
        if world.time() > departure + 1. {
            let (state, position) = get(&world)?;
            if matches!(state, StationState::Boarding { station: 1, .. }) {
                return Err("fixture still boarding at origin".into());
            }
            return Ok(position);
        }
        world.tick()?;
    }
    Err("simulation time did not advance past departure".into())
}

// TrackEnd.cs:28-45 and TrainBase.cs:588-600. Trigger on the leading axle,
// not when the body overhang first passes the end of the route.
fn track_end(audit: &mut Audit) -> Result<()> {
    let route = parse_route(
        &fixtures().join("route/runtime.csv"),
        "With Track,0,.Limit 120,500,.Limit 80",
        42,
    )?;
    let end = route
        .events
        .iter()
        .find(|e| matches!(e.kind, Event::TrackEnd))
        .ok_or("no track end event")?
        .position
        .0;
    let mut world = World::new(&route);
    let mut player = Train::new(train()?, end - 5., 10.)?;
    player.configure_roll(true, true);
    let id = world.add(player, Driver::Manual(Controls::default()));
    let sample = |world: &World<'_>| -> Result<(f64, bool)> {
        let train = world.train(id).ok_or("missing player")?;
        let car = train.cars().first().ok_or("missing lead car")?;
        let centre = train
            .render(CarIndex(0), 1.)
            .ok_or("missing lead car pose")?
            .position
            .0;
        Ok((centre + car.axle_offsets()[1] - end, car.roll.derailed))
    };
    world.tick()?;
    let (start, derailed) = sample(&world)?;
    if start >= 0. {
        return Err("front axle must start before the end".into());
    }
    audit.check("before track end", false, derailed);
    for _ in 0..240 {
        world.tick()?;
        let (offset, derailed) = sample(&world)?;
        if offset > 0. {
            audit.check("player derails past track end", true, derailed);
            return Ok(());
        }
    }
    Err("front axle did not cross track end".into())
}

fn main() -> Result<ExitCode> {
    let strict = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [arg] if arg == "--strict" => true,
        _ => return Err("only --strict is supported".into()),
    };
    let audit = run_audit()?;
    Ok(if strict && audit.differences > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn run_audit() -> Result<Audit> {
    let mut audit = Audit::default();
    consist(&mut audit)?;
    audio(&mut audit)?;
    for (code, kind, expected) in [
        ("0.0015", StationType::Normal, 100.),
        ("C:0.0015", StationType::ChangeEnds, 300.),
        ("J:3:0.0015", StationType::Jump(3), 500.),
    ] {
        let position = departure(code, kind)?;
        if !position.is_finite() {
            return Err("invalid player position".into());
        }
        audit.check(
            &format!("departure {kind:?} (mm)"),
            (expected * 1000.) as i64,
            (position * 1000.).round() as i64,
        );
    }
    track_end(&mut audit)?;
    println!(
        "{} differences in {} checks",
        audit.differences, audit.checks
    );
    Ok(audit)
}

#[test]
fn reference_runtime_matches() -> Result<()> {
    let audit = run_audit()?;
    assert_eq!(audit.checks, 25);
    assert_eq!(audit.differences, 0);
    Ok(())
}

#[test]
fn request_trigger_is_latched_and_respects_length() -> Result<()> {
    use openbve_sim::RequestResult;
    for (limit, odds, expected) in [
        (1, 100, RequestResult::Ignored),
        (0, 100, RequestResult::Stop("Brake".into())),
        (0, -1, RequestResult::Pass("Fast".into())),
    ] {
        let mut route = parse_route(
            &fixtures().join("preprocess/main.csv"),
            "With Track,0,.Sta First;;;;;;;;;;;2,5,.Stop 0,100,.StationXML station.xml,105,.Stop 1,200,.Sta Last",
            42,
        )?;
        let request = route.stations[1].request.as_mut().ok_or("request")?;
        request.max_cars = limit;
        request.probabilities = [odds, 100, 100];
        let mut world = World::new(&route);
        let id = world.add(
            Train::new(train()?, 15., 10.)?,
            Driver::Manual(Controls::default()),
        );
        for _ in 0..200 {
            world.tick()?;
        }
        let t = world.train_mut(id).ok_or("missing player")?;
        assert_eq!(t.take_request_result(), Some(expected));
        assert_eq!(t.take_request_result(), None);
    }
    Ok(())
}

#[test]
fn door_obstruction_reopens_then_clears() -> Result<()> {
    let mut route = parse_route(
        &fixtures().join("route/runtime.csv"),
        "With Track,0,.Sta First;;;;L,10,.Stop 0,50,.Sta Origin;0;0.0015;0;L;;;;10,100,.Stop 0,250,.Sta Next;;;;L,300,.Stop 0,600",
        42,
    )?;
    let s = &mut route.stations[1];
    s.reopen = 1.;
    s.reopen_limit = 1;
    s.max_interference = 30;
    s.interference = 0.3;
    let mut dat = train()?;
    dat.devices.open = DoorMode::Automatic;
    dat.devices.close = DoorMode::Automatic;
    dat.devices.door_tolerance_mm = 0.;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(dat, 100., 0.)?,
        Driver::Manual(Controls::default()),
    );
    world.initialize_station(id, 1)?;
    let mut events = vec![];
    for _ in 0..3000 {
        world.tick()?;
        let door = world.train(id).ok_or("missing player")?.doors.target()[0];
        if events.last() != Some(&door) {
            events.push(door);
        }
    }
    assert_eq!(events, [true, false, true, false]);
    assert!(world.train(id).ok_or("missing player")?.doors.secured());
    Ok(())
}

#[test]
fn linked_secondary_interior_is_independent_of_driver() -> Result<()> {
    let dir = fixtures().join("train");
    let mut model = train()?.consist()?;
    model.apply_train_xml(&dir.join("audit.xml"), CarIndex(0))?;
    let view = model.cars[2].interior.as_ref().ok_or("no alternate cab")?;
    assert_eq!(
        view.animated,
        Some(dir.join("cars/instruments.animated").canonicalize()?)
    );
    assert_eq!(view.direction[0], std::f64::consts::FRAC_PI_2);
    assert!(model.driver_view.animated.is_none());
    Ok(())
}
