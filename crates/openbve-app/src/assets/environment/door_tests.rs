//! Real-content checks are opt-in and read the installed files in place.
use super::*;
use openbve_formats::{
    route::Side,
    train::{read_extensions_cfg, read_train_dat},
};
use openbve_sim::{Controls, Driver, STEP, World};

fn check_leaves(
    playback: &Playback,
    ctx: &Inputs,
    car: usize,
    previous_doors: [f64; 2],
) -> Result<()> {
    let pose = Pose {
        position: WorldPos64(DVec3::ZERO),
        orientation: Orientation64::IDENTITY,
    };
    let draws = playback.car(car, pose, pose, ctx)?.context("missing car")?;
    let (_, instances) = playback.cars[car].as_ref().context("missing model")?;
    let mut seen = [false; 4];
    for object in instances {
        let Some(d) = object.model.declaration.as_ref() else {
            continue;
        };
        let Some(Some(first)) = d.states.first() else {
            continue;
        };
        let Some(name) = first.rsplit(['/', '\\']).next() else {
            continue;
        };
        let Some(slot) = ["doorL_L.b3d", "doorL_R.b3d", "doorR_L.b3d", "doorR_R.b3d"]
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        seen[slot] = true;
        // Analytic SP1900 leaf travel in metres. The trailing comparison
        // accepts both possible command values (Notation.cs:975-1004).
        let expected = |fraction: f64| {
            let travel = (2.1 * fraction - 1.08 - 0.145 * (12. * fraction).sin()).max(0.) * 0.75;
            let dz = if slot == 0 || slot == 3 {
                -travel
            } else {
                travel
            };
            d.position + DVec3::Z * dz
        };
        let parts = object.model.states.first().context("missing door state")?;
        anyhow::ensure!(!parts.is_empty(), "empty door mesh {name}");
        for part in parts {
            let draw = draws
                .iter()
                .find(|draw| draw.meshlet.first_index == part.meshlet.first_index)
                .context("door leaf missing from draw list")?;
            let Placement::Moving { current, previous } = draw.placement else {
                anyhow::bail!("door was static")
            };
            for (frame, sample) in [(current, ctx.doors), (previous, previous_doors)] {
                let fraction = sample[slot / 2];
                let target = expected(fraction);
                anyhow::ensure!(
                    frame.position.0.distance(target) < 1e-7,
                    "car {car}, {name} at {fraction:.3}: {:?} vs {target:?}",
                    frame.position.0
                );
            }
        }
    }
    anyhow::ensure!(seen == [true; 4], "car {car}: door models found {seen:?}");
    Ok(())
}

#[test]
fn installed_sp1900_doors_follow_both_sides_and_ats() -> Result<()> {
    let (Some(folder), Some(route)) = (
        std::env::var_os("OPENBVE_SP1900_TRAIN"),
        std::env::var_os("OPENBVE_SP1900_ROUTE"),
    ) else {
        return Ok(());
    };
    let folder = Path::new(&folder);
    let route = openbve_formats::route::read_route(Path::new(&route), None, 1)?;
    let dat = read_train_dat(&folder.join("train.dat"), None)?;
    let consist = read_extensions_cfg(&folder.join("extensions.cfg"), None, &dat)?;
    let mut train = Train::with_consist(dat, consist.clone(), 1500., 0.)?;
    crate::sound::Soundscape::new(Some(folder))?.configure_doors(&mut train);
    let durations = [train.doors.open_seconds, train.doors.close_seconds];
    assert!((durations[0] - 3.821406).abs() < 1e-5 && (durations[1] - 6.194898).abs() < 1e-5);
    let mut assets = Assets::default();
    let _atlas = assets.begin_page(Some(&consist));
    let playback = assets.playback();
    let mut ats = crate::safety::Safety::load(folder, train.specification())?;
    let controls = Controls {
        emergency: true,
        ..Default::default()
    };
    let mut world = World::new(&route);
    let id = world.add(train, Driver::Manual(controls));
    let ui = crate::overlay::State::default();
    let pose = Pose {
        position: WorldPos64(DVec3::ZERO),
        orientation: Orientation64::IDENTITY,
    };
    let mut checks = 0;
    let mut previous = None;
    let mut non_zero_panel = false;
    for (index, side) in [Side::Left, Side::Right].into_iter().enumerate() {
        for (opening, duration) in [true, false].into_iter().zip(durations) {
            let t = world.train_mut(id).context("missing train")?;
            if opening {
                t.open_doors(side);
            } else {
                t.doors.close(side);
            }
            let frames = (duration / STEP).ceil() as u32;
            for tick in 1..=frames + 1 {
                world.tick()?;
                let train = world.train(id).context("missing train")?;
                ats.update(&route, id, train, world.signals(), controls, world.time())?;
                if tick != 1 && tick % 25 != 0 && tick != frames + 1 {
                    continue;
                }
                let view = Viewpoint {
                    ui: &ui,
                    automatic: false,
                    zoom: 1.,
                    panel: Some(&ats.panel),
                    controls,
                    world: &world,
                    id,
                    eye: pose,
                    mode: crate::Camera::Exterior,
                    track_anchor: None,
                    alpha: 0.5,
                    timetable: false,
                    wiper_speed: 0,
                    cab_car: 0,
                    panel_transform: [0., 0., 1.],
                };
                let mut ctx =
                    playback
                        .inputs(&view, train, &route)
                        .car(&route, train.position(), pose);
                let at = |tick| (f64::from(tick) * STEP / duration).min(1.);
                let progress = 0.5 * (at(tick - 1) + at(tick));
                let fraction = if opening { progress } else { 1. - progress };
                assert!((ctx.doors[index] - fraction).abs() < 1e-10);
                assert_eq!(ctx.doors[1 - index], 0.);
                for (slot, &value) in ats.panel.iter().enumerate() {
                    non_zero_panel |= value != 0;
                    assert_eq!(
                        ctx.query(Variable::SafetyPluginState, Some(slot as i32)),
                        f64::from(value)
                    );
                }
                for car in 0..train.cars().len() {
                    check_leaves(&playback, &ctx, car, previous.unwrap_or(ctx.doors))?;
                    checks += 1;
                }
                previous = Some(ctx.doors);
            }
            eprintln!(
                "{side:?} opening={opening} duration={duration:.4}s, ATS {} panel 21/22 = {:?}",
                ats.name(),
                &ats.panel[21..=22]
            );
        }
    }
    eprintln!(
        "{checks} checks of four door groups, {} Elapse calls",
        ats.calls
    );
    ats.unload()?;
    anyhow::ensure!(non_zero_panel, "no active ATS panel values");
    Ok(())
}
