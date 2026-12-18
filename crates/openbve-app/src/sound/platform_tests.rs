use super::*;
use openbve_formats::route::parse_route;
use openbve_sim::{Controls, Driver, World};

const TONE: &[u8] = include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav");

fn pcm(scene: &mut Soundscape, ear: DVec3) -> f64 {
    let mut block = [[0.; 2]; BLOCK];
    scene.mixer.render(
        Listener {
            position: ear,
            ..Default::default()
        },
        &mut block,
    );
    (block
        .iter()
        .flatten()
        .map(|&s| f64::from(s).powi(2))
        .sum::<f64>()
        / (2 * BLOCK) as f64)
        .sqrt()
}

#[test]
fn terminal_midroute_and_jump_play_once_on_the_boarding_clock() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let sound = dir.path().join("Railway/Sound");
    let folder = dir.path().join("Railway/Route");
    fs::create_dir_all(&sound)?;
    fs::create_dir_all(&folder)?;
    fs::write(sound.join("In.wav"), TONE)?;
    fs::write(sound.join("Out.wav"), TONE)?;
    fs::write(folder.join("bell.wav"), TONE)?;
    fs::write(
        folder.join("station.xml"),
        "<openBVE><Station><Name>Second</Name><ArrivalSound><Filename>bell.wav</Filename><Radius>22</Radius></ArrivalSound><DepartureSound>bell.wav</DepartureSound><Doors>R</Doors></Station></openBVE>",
    )?;
    let path = folder.join("route.csv");
    let route = parse_route(
        &path,
        "With Track\n0,.Sta First;10.0000;10.0020;0;-1;0;0;in.wav;10;0;OUT.wav\n100,.Stop 0\n300,.StationXML station.xml\n400,.Stop 0\n600,.Pitch 0",
        1,
    )?;
    let mut scene = Soundscape::new(None)?;
    scene.load_announcements(&route, &path)?;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(crate::demo_train()?, 100., 0.)?,
        Driver::Manual(Controls::default()),
    );
    for station in [0, 1, 0] {
        if world.ticks() == 0 {
            world.initialize_station(id, station)?;
        } else {
            world.jump(id, station)?;
        }
        scene.reset_announcements();
        world.tick()?;
        let train = world.train(id).context("train")?;
        let state = train.boarding_clock();
        let Some((_, departure)) = state else {
            anyhow::bail!("expected boarding {state:?}")
        };
        let ear = route
            .track
            .follow(TrackDistance(train.position()), false)?
            .position
            .0;
        scene
            .platform
            .tick(&mut scene.mixer, state, world.time(), ear);
        assert!(pcm(&mut scene, ear) > 0.);
        let duration = Clip::decode(TONE.to_vec())?.duration_seconds();
        for _ in 0..=(duration / STEP).ceil() as usize {
            pcm(&mut scene, ear);
        }
        scene
            .platform
            .tick(&mut scene.mixer, state, departure - duration - STEP, ear);
        assert_eq!(pcm(&mut scene, ear), 0.);
        scene
            .platform
            .tick(&mut scene.mixer, state, departure - duration, ear);
        assert!(pcm(&mut scene, ear) > 0.);
        scene.platform.tick(&mut scene.mixer, state, departure, ear);
        assert_eq!(scene.mixer.voices(), 1);
    }
    Ok(())
}

#[test]
fn doppler_at_a_distant_world_origin_reaches_f1() -> Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("pa.wav"), TONE)?;
    let path = dir.path().join("route.csv");
    let route = parse_route(
        &path,
        "With Track\n0,.Pitch 0\n57000,.Doppler pa.wav;5;2\n57100,.Pitch 0",
        1,
    )?;
    let mut s = Soundscape::new(None)?;
    s.load_announcements(&route, &path)?;
    s.set_interior(true);
    let ear = route.track.follow(TrackDistance(57000.), false)?.position.0 + DVec3::Y * 2.;
    s.platform.tick(&mut s.mixer, None, 0., ear);
    assert!(pcm(&mut s, ear) > 0.001);
    s.platform.tick(&mut s.mixer, None, STEP, DVec3::ZERO);
    assert_eq!(s.mixer.voices(), 0);
    Ok(())
}

#[test]
fn ats_subticks_preserve_one_shot_loop_and_stop() -> Result<()> {
    let mut s = Soundscape::new(None)?;
    let train = Train::new(crate::demo_train()?, 100., 0.)?;
    let route = crate::demo_route()?;
    s.ats
        .insert(255, AtsSound::new(Clip::mono(RATE, vec![0.5; BLOCK * 3])?));
    let mut commands = [-10000; 256];
    for command in [1, 2, 0, -10000] {
        commands[255] = command;
        s.plugin(&commands);
        s.peak = 0.;
        s.tick(&train, &route, DVec3::Z * 100.)?;
        assert_eq!(s.peak > 0., command != -10000);
    }
    commands[255] = 1;
    s.plugin(&commands);
    commands[255] = 2;
    s.plugin(&commands);
    s.tick(&train, &route, DVec3::Z * 100.)?;
    assert!(s.peak > 0.);
    Ok(())
}

#[test]
fn placed_animated_loops_and_state_chimes_survive_page_replacement() -> Result<()> {
    use crate::assets::{Assets, Inputs};
    use openbve_render::geometry::MeshAtlas;
    let dir = tempfile::tempdir()?;
    let folder = dir.path();
    fs::write(folder.join("pa.wav"), TONE)?;
    fs::write(
        folder.join("loop.animated"),
        "[Sound]\nFileName=pa.wav\nPosition=2,2,0\nVolumeFunction=0.8\nPitchFunction=1",
    )?;
    fs::write(
        folder.join("bell.animated"),
        "[Object]\nStates=a.csv,b.csv\nStateFunction=time\n[StateChangeSound]\nFileNames=,pa.wav",
    )?;
    for name in ["a.csv", "b.csv"] {
        fs::write(
            folder.join(name),
            "CreateMeshBuilder\nAddVertex,0,0,0\nAddVertex,0,1,0\nAddVertex,1,0,0\nAddFace2,0,1,2",
        )?;
    }
    let train = Train::new(crate::demo_train()?, 100., 0.)?;
    let path = folder.join("route.csv");
    for (file, is_loop) in [("loop", true), ("bell", false)] {
        let route = parse_route(
            &path,
            &format!(
                "Structure.FreeObj(1) {file}.animated\nWith Track\n0,.Pitch 0\n100,.FreeObj 0;1;3;0\n200,.Pitch 0"
            ),
            1,
        )?;
        let mut s = Soundscape::new(None)?;
        let ear = route.track.follow(TrackDistance(100.), false)?.position.0;
        for time in [0., 1.] {
            let mut assets = Assets::default();
            assets.load_route(&mut MeshAtlas::default(), &route, &path, 100.)?;
            let page = assets.playback().speakers;
            assert_eq!(page.len(), 1);
            let host = Inputs::for_sound(&train, ear, time, None, Controls::default());
            s.world_tick(&page, &host, &route, ear)?;
            assert_eq!(pcm(&mut s, ear) > 0., is_loop || time == 1.);
            s.world_tick(&page, &host, &route, ear)?;
            assert!(s.mixer.voices() <= 1);
        }
        s.reset_announcements();
        assert_eq!(s.mixer.voices(), 0);
    }
    Ok(())
}

// Optional installed-content probe. Measure only the station bus, excluding
// engine, door and plugin voices that could hide a missing announcement.
#[test]
fn installed_platform_rms() -> Result<()> {
    let Some(path) = std::env::var_os("OPENBVE_PLATFORM_ROUTE") else {
        return Ok(());
    };
    let path = Path::new(&path);
    let route = openbve_formats::route::read_route(path, None, 1)?;
    let mut s = Soundscape::new(None)?;
    s.load_announcements(&route, path)?;
    let mut world = World::new(&route);
    let dat = if let Some(folder) = std::env::var_os("OPENBVE_PLATFORM_TRAIN") {
        let vfs = AssetVfs::new(Path::new(&folder))?;
        openbve_formats::train::read_train_dat(&vfs.file(Path::new("."), "train.dat")?.0, None)?
    } else {
        crate::demo_train()?
    };
    let train = Train::new(dat, 0., 0.)?;
    let id = world.add(train, Driver::Manual(Controls::default()));
    let mut count = 0;
    for (index, stop) in route.stations.iter().enumerate() {
        if stop.departure_sound.is_empty() || stop.stops.is_empty() {
            continue;
        }
        if count == 0 {
            world.initialize_station(id, index)?;
        } else {
            world.jump(id, index)?;
        }
        s.reset_announcements();
        let now = world.time();
        world.tick()?;
        let train = world.train(id).context("missing train")?;
        let (station, end) = train.boarding_clock().context("boarding")?;
        assert_eq!(index, station);
        let ear = crate::scene::eye(&world, train, crate::engine::Camera::Cab, 0, 0., 1.)?
            .position
            .0;
        s.set_interior(true);
        anyhow::ensure!(
            end.is_finite() && end >= now && end - now < 3600.,
            "invalid boarding clock"
        );
        let mut values = Vec::new();
        let mut first = None;
        let mut time = now;
        while time <= end + STEP {
            let player = world.train(id).context("platform train")?;
            s.platform_tick(player, time, ear);
            if s.mixer.voices() != 0 {
                first.get_or_insert(time);
                values.push(pcm(&mut s, ear));
            }
            time = world.time();
            world.tick()?;
        }
        anyhow::ensure!(
            values.iter().any(|&x| x > 0.001),
            "no announcement {}",
            stop.name
        );
        let rms = (values.iter().map(|x| x * x).sum::<f64>() / values.len() as f64).sqrt();
        eprintln!(
            "PA_RMS {} {:.4} {:.4} {:.6} {:?}",
            stop.name,
            first.context("missing trigger")?,
            end,
            rms,
            values
        );
        count += 1;
        if count == 2 {
            break;
        }
    }
    assert_eq!(count, 2);
    Ok(())
}

#[test]
fn moving_train_must_stop_and_open_the_platform_side_before_arrival() -> Result<()> {
    use openbve_formats::{route::Side, train::DoorMode};
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("in.wav"), TONE)?;
    let path = dir.path().join("route.csv");
    let route = parse_route(
        &path,
        "With Track\n0,.Pitch 0\n50,.Sta Mid;;;0;-1;0;0;in.wav;10;0;in.wav\n100,.Stop 0;5;5\n200,.Sta Last\n250,.Stop 0",
        1,
    )?;
    let mut dat = crate::demo_train()?;
    dat.devices.open = DoorMode::Manual;
    let mut s = Soundscape::new(None)?;
    s.load_announcements(&route, &path)?;
    let mut world = World::new(&route);
    let id = world.add(
        Train::new(dat, 99., 2.)?,
        Driver::Manual(Controls::default()),
    );
    let ear = DVec3::Z * 100.;
    for stage in 0..3 {
        let train = world.train_mut(id).context("player")?;
        if stage > 0 {
            train.set_benchmark_velocity(0.)?;
            train.open_doors(if stage == 1 { Side::Right } else { Side::Left });
        }
        let now = world.time();
        world.tick()?;
        let train = world.train(id).context("train")?;
        s.platform_tick(train, now, ear);
        assert_eq!(pcm(&mut s, ear) > 0., stage == 2);
    }
    Ok(())
}
