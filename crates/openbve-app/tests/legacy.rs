//! Opt-in full CSV + train integration. The dataset, plugins and x86 worker
//! live only in target/phase6/ats-check, outside the user's installation.
#![cfg(windows)]

#[path = "../src/safety.rs"]
mod safety;

use anyhow::{Context, Result, ensure};
use openbve_formats::{
    route::{Side, read_route},
    train::{read_extensions_cfg, read_train_dat},
};
use openbve_plugin_host::Event;
use openbve_sim::{Controls, Driver, HZ, StationState, Train, World};
use safety::replay::{self, Command as Action};
use std::{env, io::Write, path::Path, process::Command};

#[test]
fn legacy_driving() -> Result<()> {
    if env::var_os("OPENBVE_LEGACY_TEST").is_none() {
        return Ok(());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/phase6/ats-check")
        .canonicalize()?;
    let Some(dataset) = env::var_os("OPENBVE_LEGACY_CHILD") else {
        let mut passed = true;
        let routes: &[&str] = if env::var_os("OPENBVE_SP1900_2022").is_some() {
            &["TML2022"]
        } else {
            &["TML", "EAL"]
        };
        for &route in routes {
            let output = Command::new(env::current_exe()?)
                .args(["--exact", "legacy_driving", "--nocapture"])
                .env("OPENBVE_LEGACY_CHILD", route)
                .env(
                    "OPENBVE_PLUGIN_WORKER",
                    root.join("worker/openbve-plugin-worker.exe"),
                )
                .env("TMP", &root)
                .env("TEMP", &root)
                .current_dir(&root)
                .output()?;
            let log = String::from_utf8_lossy(&output.stderr);
            std::fs::write(
                root.join(format!("{route}-telemetry.log")),
                output.stderr.as_slice(),
            )?;
            eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), log);
            passed &= output.status.success();
            if route.starts_with("TML") {
                ensure!(
                    log.contains("preferred=0x6C900000 actual=0x6C900000"),
                    "SelTrac not at preferred address"
                );
            }
        }
        ensure!(passed, "departure telemetry failed");
        return Ok(());
    };
    let (file, train, name) = if dataset == "TML2022" {
        ("TMLDN 20144.csv", "MTR TML SP1900 EMU ver2022", "TUM")
    } else if dataset == "TML" {
        ("TMLDN 20144.csv", "MTR TML SP1900 EMU", "TUM")
    } else {
        (
            "東鐵線南行 (羅湖→金鐘) [CBTC移動閉塞前車跟馳].csv",
            "MTR R-Train EMU 2023 - TGMT-EX",
            "LOW",
        )
    };
    let folder = root.join(train);
    let tag = if dataset == "TML2022" {
        "TUM2022"
    } else {
        name
    };
    let logfile = root.join(format!("{tag}-driving.csv"));
    eprintln!("Testing {file} with {train}");
    safety::check_capture(&logfile, Some(&folder), Some(&root.join(file)))?;
    let mut log = std::io::BufWriter::new(std::fs::File::create(logfile)?);
    writeln!(
        log,
        "tick,seconds,position_m,speed_mps,brake,power,emergency,mode,target_kph,brake_pressure_pa,beacons,driver_brake,station,score,accel_mps2,perceived_mps,bc_kpa,bp_kpa,sap_kpa,ats_power,ats_brake,constant_speed,last_beacon_m,last_signal_distance_m,next_stop_m,backward_m,forward_m"
    )?;
    let route = read_route(&root.join(file), None, 1)?;
    let start = route
        .stations
        .iter()
        .position(|s| s.name.trim() == name)
        .context("initial station")?;
    let dat = read_train_dat(&folder.join("train.dat"), None)?;
    let consist = read_extensions_cfg(&folder.join("extensions.cfg"), None, &dat)?;
    let power = dat.handles.driver_power.min(dat.handles.power);
    let mut world = World::new(&route);
    let id = world.add(
        Train::with_consist(dat, consist, 0., 0.)?,
        Driver::Manual(Controls::default()),
    );
    let initial = world.initialize_station(id, start)?;
    let t = world.train(id).context("train")?;
    let first = t.position();
    eprintln!(
        "{name} time={} pos={first} stations={} sections={} initial={initial:?} power={power}",
        world.time(),
        route.stations.len(),
        route.sections.len()
    );
    let mut ats = safety::Safety::load(&folder, t.specification())?;
    ats.initialize();
    let mut beacons = 0;
    let mut sounds = 0;
    let mut panels = 0;
    let mut filtered = 0;
    let mut speed = 0_f64;
    let mut powered = false;
    let mut opened = false;
    let mut late_brake = false;
    let mut driver = initial;
    let mut actual = initial;
    let tml = name == "TUM";
    let go = replay::launch(tml);
    let hz = u64::from(HZ);
    let extended = env::var_os("OPENBVE_LEGACY_EXTENDED").is_some();
    let duration = go + hz * if extended { 5400 } else { 130 };
    let mut retry = None;
    let mut stopped_ticks = 0;
    let mut last_station = start;
    let mut reached = false;
    let mut last_beacon = None;
    let mut last_signal = None;
    let mut stop_index = start;
    let mut minimum_speed = 0.0_f64;
    let mut crossing = None;
    let mut previous_handles = None;
    let mut window_ticks = 0;
    for i in 0..duration {
        for action in replay::actions(tml, i) {
            match action {
                Action::Close => world
                    .train_mut(id)
                    .context("train")?
                    .doors
                    .close(Side::Both),
                Action::Controls(c) => driver = c,
                Action::Key(key, true) => ats.events.push(Event::KeyDown(key)),
                Action::Key(key, false) => ats.events.push(Event::KeyUp(key)),
            }
        }
        if let Some(k) = retry {
            if i == k {
                driver.brake = 7;
            }
            if i == k + 15 {
                driver.brake = 8;
            }
            if i == k + 30 {
                ats.events.push(Event::KeyDown(0));
            }
            if i == k + 45 {
                ats.events.push(Event::KeyUp(0));
                retry = None;
            }
        }
        world.set_driver(id, Driver::Manual(driver));
        let time = world.time();
        let old = std::mem::take(&mut ats.panel);
        let old_sound = ats.sound;
        let mut error = None;
        for b in world.drain_beacons() {
            if i != 0 {
                beacons += 1;
                eprintln!(
                    "{}m beacon {} data={} aspect={:?} distance={:?} tick={i}",
                    b.position.0, b.kind, b.data, b.aspect, b.distance
                );
            }
            last_beacon = Some(b.position.0);
            last_signal = b.distance;
            ats.beacon(b);
        }
        ats.observe(world.preceding(id));
        world.tick_with(|id, t, s, c| {
            match ats.update(&route, id, t, s, c, time) {
                Ok(a) => actual = a,
                Err(e) => error = Some(e),
            }
            if actual != c {
                filtered += 1;
            }
            actual
        })?;
        if let Some(e) = error {
            return Err(e);
        }
        let player = world.train_mut(id).context("train")?;
        player.doors.unlocked = ats.unlocked();
        player.set_constant_speed(ats.returned.const_speed);
        if !old.is_empty() && old.iter().zip(&ats.panel).take(256).any(|(a, b)| a != b) {
            panels += 1;
        }
        if i > 0 && old_sound != ats.sound {
            sounds += 1;
        }
        let t = world.train(id).context("train")?;
        speed = speed.max(t.speed());
        opened |= !t.doors.secured();
        powered |= opened
            && t.doors.secured()
            && actual.power > 0
            && driver.power == 0
            && ats.panel.get(70) == Some(&0);
        late_brake |= powered && actual.brake > 0 && t.speed() > 1.;
        ensure!(ats.panel.len() >= 256, "short ATS panel");
        if t.speed().abs() < 0.01 && speed > 1. {
            stopped_ticks += 1;
        } else {
            stopped_ticks = 0;
        }
        minimum_speed = minimum_speed.min(t.speed());
        if tml && t.position() >= 41833. && crossing.is_none() {
            crossing = Some(t.speed());
            eprintln!(
                "grade crossing tick={i} front_m={} speed_mps={} acceleration_mps2={} handles={:?}",
                t.position(),
                t.speed(),
                t.acceleration(),
                ats.returned
            );
        }
        let marker = loop {
            let Some(s) = route.stations.get(stop_index) else {
                break None;
            };
            if let Some(m) = t.station_stop(s)
                && t.position() <= m.position.0 + m.forward
            {
                break Some(m);
            }
            stop_index += 1;
        };
        let in_window = tml
            && ((34910.0..34933.0).contains(&t.position())
                || (41820.0..41865.0).contains(&t.position()));
        window_ticks = if in_window { window_ticks + 1 } else { 0 };
        let h = ats.returned;
        let changed = previous_handles.replace(h) != Some(h);
        if i % hz == 0 || changed || stopped_ticks == hz || (in_window && window_ticks <= 60 * hz) {
            let car = t
                .cars()
                .get(t.specification().cab.car.0)
                .context("driver")?;
            let p = car.brake.pressures();
            let optional = |v: Option<f64>| v.map(|x| x.to_string()).unwrap_or_default();
            writeln!(
                log,
                "{i},{time},{},{},{},{},{},{},{},{},{beacons},{},\"{:?}\",{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                t.position(),
                t.speed(),
                actual.brake,
                actual.power,
                actual.emergency,
                ats.panel[70],
                ats.panel[11],
                p.cylinder,
                driver.brake,
                t.station(),
                world.score(id).context("score")?.current,
                t.acceleration(),
                car.perceived_speed,
                p.cylinder / 1000.,
                p.pipe / 1000.,
                p.straight / 1000.,
                h.power,
                h.brake,
                h.const_speed,
                optional(last_beacon),
                optional(last_signal),
                optional(marker.map(|m| m.position.0)),
                optional(marker.map(|m| m.backward)),
                optional(marker.map(|m| m.forward))
            )?;
        }
        if i == 0 || i == go || i == go + 15 * hz || i == go + 90 * hz {
            eprintln!(
                "{}s front={} speed={} {actual:?} beacons={beacons} modes={:?} target={:?} doors={:?}",
                i / hz,
                t.position(),
                t.speed(),
                ats.panel.get(70..80),
                ats.panel.get(11),
                t.doors.fraction()
            );
        }
        if stopped_ticks == hz {
            eprintln!(
                "stop at {}m station={:?} time={time} handles={actual:?} target={:?}",
                t.position(),
                t.station(),
                ats.panel.get(11)
            );
        }
        if extended && stopped_ticks > 0 && stopped_ticks % hz == 0 {
            if let StationState::Boarding { station, departure } = t.station() {
                // Semi-automatic doors (SP1900 ver2022) can reach Boarding
                // before the scripted driver gets its first one-second poll.
                // Remember the stop so we never reopen after departure.
                last_station = station;
                if station + 1 == route.stations.len() {
                    reached = true;
                    break;
                }
                if time >= departure {
                    world
                        .train_mut(id)
                        .context("train")?
                        .doors
                        .close(Side::Both);
                }
            } else if let Some((index, s)) = route
                .stations
                .iter()
                .enumerate()
                .skip(last_station + 1)
                .find(|(_, s)| {
                    t.station_stop(s).is_some_and(|m| {
                        let d = m.position.0 - t.position();
                        d < m.backward && d > -m.forward
                    })
                })
            {
                last_station = index;
                eprintln!("Opening doors at {} ({index})", s.name);
                world.train_mut(id).context("train")?.open_doors(s.doors);
            } else if stopped_ticks >= hz * 180 {
                eprintln!("No further departure after 180s at {}m", t.position());
                break;
            } else if t.doors.secured() && stopped_ticks % (hz * 5) == 0 {
                retry = Some(i + 1);
            }
        }
    }
    eprintln!(
        "{name}: calls={} beacons={beacons} panel_changes={panels} sound_changes={sounds} interventions={filtered} max_mps={speed} final_m={} recorded_stops={}",
        ats.calls,
        world.train(id).context("train")?.position(),
        world.score(id).context("score")?.stops.len()
    );
    ats.unload()?;
    if extended {
        let stops = &world.score(id).context("score")?.stops;
        let missed = (start..route.stations.len())
            .filter(|i| !stops.iter().any(|s| s.station == *i))
            .collect::<Vec<_>>();
        eprintln!("min_speed_mps={minimum_speed} missing_stations={missed:?}");
        ensure!(reached, "{name} did not reach its terminal");
        if tml {
            ensure!(
                crossing.is_some_and(|v| v > 0.) && minimum_speed > -0.01,
                "TML hill start or rollback regression"
            );
        }
        ensure!(
            stops
                .iter()
                .map(|s| s.station)
                .eq(start..route.stations.len()),
            "out of order stop sequence"
        );
        ensure!(
            missed.is_empty() && stops.len() == route.stations.len() - start,
            "{name} incomplete stop sequence"
        );
    }
    ensure!(
        speed > 1.
            && beacons >= 2
            && panels > 0
            && sounds > 0
            && filtered > 0
            && powered
            && late_brake,
        "no ATO drive and brake telemetry"
    );
    Ok(())
}
