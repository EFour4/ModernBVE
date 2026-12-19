//! Golden cases derived from Route.CsvRw/Namespaces, RouteData, ApplyRouteData
//! and OpenBveApi/Routes/Track.SmoothTurns. Studio legacy_routes supplied
//! the pole/rail inheritance scenarios (LICENSE-Studio-MIT).
use openbve_formats::{FormatError, route::*};
use std::path::Path;
fn csv(src: &str) -> Result<Route, FormatError> {
    parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/route/runtime.csv"),
        src,
        42,
    )
}

#[test]
fn sigf_uses_a_builtin_only_when_available() -> Result<(), FormatError> {
    let route = csv("With Track\n0,.Pitch 0\n25,.SigF 2;1,.SigF 9;1,.Section 0;2;4\n75,.Pitch 0")?;
    let heads = route
        .blocks
        .iter()
        .flat_map(|b| &b.objects)
        .filter_map(|obj| {
            if let Object::Signal {
                model,
                compatibility: true,
                ..
            } = obj
            {
                Some(*model)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(heads, [2]);
    assert!(
        route
            .warnings
            .iter()
            .any(|w| w.message.contains("compatibility signal 2"))
    );
    assert!(
        route
            .warnings
            .iter()
            .any(|w| w.message.contains("signal object 9 not loaded"))
    );
    Ok(())
}

#[test]
fn signal_heads_follow_relative_sections_and_preserve_hidden_blocks() -> Result<(), FormatError> {
    let route = csv(
        "Signal(23).Load bank\\starter.animated\nSignal(3) four;glow\nWith Track\n0,.Pitch 0\n28,.SigF 23;1,.Section 0;1;3;4\n50,.Sig 3;;-2;-1;90\n60,.Signal 2;;0;-1\n80,.SigF 3;-1;1;2\n100,.Relay 2;-1\n130,.Section 0;4",
    )?;
    assert_eq!(route.settings.signals[&23].file, r"bank\starter.animated");
    assert_eq!(route.settings.signals[&3].glow.as_deref(), Some("glow"));
    let heads = route
        .blocks
        .iter()
        .flat_map(|b| &b.objects)
        .filter_map(|object| {
            if let Object::Signal {
                model,
                section,
                show,
                post,
                compatibility,
                pose,
                ..
            } = object
            {
                Some((
                    *model,
                    *section,
                    *show,
                    *post,
                    *compatibility,
                    pose.offset.y,
                ))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        heads,
        [
            (23, 1, true, false, false, 0.),
            (2, 2, true, true, true, 4.8),
            (0, 3, false, false, true, 4.8),
            (3, 2, true, false, false, 2.),
            (8, 4, true, true, true, 4.8),
        ]
    );
    assert_eq!(route.sections.len(), 4);
    assert!(route.sections[2].invisible);
    Ok(())
}

#[test]
fn csv_b3d_compatibility_preserves_baked_interior_light() -> Result<(), FormatError> {
    // Object.CsvB3d/Plugin.NewParser.cs and MeshBuilder.cs. A second
    // texture declaration matters even if both names resolve to one image.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let fallback = csv("With Track\n0\n25")?;
    assert!(fallback.legacy_object_lighting(true));
    assert!(!fallback.legacy_object_lighting(false));
    let on = csv("Options.EnableBveTsHacks 1\nWith Track\n0\n25")?;
    let off = csv("Options.EnableHacks 0\nWith Track\n0\n25")?;
    assert!(on.legacy_object_lighting(false));
    assert!(!off.legacy_object_lighting(true));
    for (night, enabled, ext, unlit) in [
        ("door.bmp", true, "CSV", true),
        ("lit.bmp", true, "b3d", true),
        ("door.bmp", false, "csv", false),
        ("", true, "csv", false),
        ("door.bmp", true, "x", false),
    ] {
        let path = root.join("door").with_extension(ext);
        let mut mesh = openbve_formats::mesh::parse_csv(
            &format!(
                "CreateMeshBuilder\nAddVertex,0,0,0\nAddVertex,1,0,0\nAddVertex,0,1,0\nAddFace,0,1,2\nLoadTexture,door.bmp,{night}"
            ),
            &path,
        )?;
        mesh.apply_legacy_lighting(&path, enabled);
        assert_eq!(mesh.batches[0].material.disable_lighting, unlit);
    }
    Ok(())
}

#[test]
fn csv_skips_only_argumentless_periods_before_qualifying_track_commands() -> Result<(), FormatError>
{
    let route = csv("With Track\n0,.Pitch 5,.\n.\n25,.Pitch 12\n50")?;
    assert!(route.warnings.is_empty(), "{:?}", route.warnings);
    assert_eq!(route.commands.len(), 2);
    assert_eq!(route.commands[1].name, "track.pitch");
    assert_eq!(route.commands[1].position, 25.);
    let invalid = csv("With Track\n0,. 12,.Unknown 1\n25")?;
    assert_eq!(invalid.warnings.len(), 2);
    Ok(())
}

#[test]
fn bare_csv_station_annotations_do_not_move_beacons() -> Result<(), FormatError> {
    // PreprocessSortByTrackPosition uses strict TryParseDouble, not a VB numeric prefix.
    let route = csv(
        "With Track\n0\n25\n50;;KAT\n.Beacon 13;0;0;27\n75;;;TAW\n.Beacon 14;0;0;123\n100\n.Beacon 17;0;0;1",
    )?;
    assert!(route.warnings.is_empty(), "{:?}", route.warnings);
    let positions: Vec<_> = route
        .commands
        .iter()
        .filter(|command| command.name == "track.beacon")
        .map(|command| command.position)
        .collect();
    assert_eq!(positions, [25., 25., 100.]);
    let invalid = csv("With Track\n0,Track.Future;;ABC,Options.Unknown 1\n25")?;
    assert_eq!(invalid.warnings.len(), 2);
    Ok(())
}

/// Verification against the isolated integration dataset, independent of
/// the running ATO so that stops beyond any interruption are checked too.
#[test]
fn tml_seltrac_beacons_and_stop_posts() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var_os("OPENBVE_LEGACY_TEST").is_none() {
        return Ok(());
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/phase6/ats-check");
    let route = read_route(&root.join("TMLDN 20144.csv"), None, 1)?;
    let folder = root.join("MTR TML SP1900 EMU");
    let dat = openbve_formats::train::read_train_dat(&folder.join("train.dat"), None)?;
    let consist =
        openbve_formats::train::read_extensions_cfg(&folder.join("extensions.cfg"), None, &dat)?;
    assert_eq!(consist.cars.len(), 8);
    assert_eq!(consist.cars[0].beacon_receiver, 12.55);
    let train = openbve_sim::Train::with_consist(dat, consist, 0., 0.)?;
    let signals: Vec<_> = route
        .events
        .iter()
        .filter_map(|e| {
            if let Event::Transponder { kind: 14, data, .. } = e.kind {
                let x = route.track.elements().get(e.element.0)?.start.0 + e.delta;
                Some((x, data))
            } else {
                None
            }
        })
        .collect();
    assert_eq!((route.stations.len(), signals.len()), (27, 27));
    for (i, (station, &(receiver, data))) in route.stations.iter().zip(&signals).enumerate() {
        let stop = train
            .station_stop(station)
            .ok_or("no usable platform marker")?;
        let next = train
            .station_stop(&route.stations[(i + 1).min(26)])
            .ok_or("no next marker")?;
        // The paired four-digit fields line up with the two posts in
        // 25 m blocks. Do not round, offset or unpack them in the simulator.
        let here = f64::from(data / 10000) * 25.;
        let there = f64::from(data % 10000) * 25.;
        let lead = match i {
            0 => 10.,
            1..=9 => 5.,
            _ => 25.,
        };
        assert_eq!(receiver, here - lead, "station {i}");
        assert!((here - stop.position.0).abs() <= 0.5, "station {i}");
        assert!((there - next.position.0).abs() <= 0.5, "station {i}");
        assert_eq!((stop.backward, stop.forward), (5., 5.));
    }
    Ok(())
}
#[test]
fn block_inheritance_and_turn_event_boundaries() -> Result<(), FormatError> {
    let r = csv(
        "Options.CantBehavior 1\nRoute.Gauge 1067\nWith Track\n100,.Curve -500;-90,.Pitch 12,.Turn 0,.Adhesion 75,.Height 1\n109.5,.Brightness 128\n110,.Limit 72;-1;2\n150,.Height 5,.Curve 200\n",
    )?;
    assert_eq!(r.track.gauge().0, 1.067);
    assert_eq!(r.blocks.len(), 28);
    assert_eq!(r.blocks[1].height, 3.);
    assert_eq!(r.blocks[1].geometry.pitch, 0.012);
    assert_eq!(r.blocks[1].geometry.cant, 0.09);
    assert_eq!(r.blocks[1].geometry.adhesion, 0.75);
    assert_eq!(r.blocks[1].geometry.turn, None);
    assert_eq!(r.blocks[2].geometry.radius, 0.);
    assert_eq!(r.track.elements().len(), 136);
    assert!(r.events.iter().any(|e| e.element.0 == 1
        && e.delta == 4.5
        && matches!(e.kind,Event::Brightness(x) if x==128./255.)));
    assert!(r.events.iter().any(|e| e.element.0 == 2
        && e.delta == 0.
        && matches!(e.kind,Event::Limit{speed,..} if (speed-20.).abs()<1e-10)));
    Ok(())
}
#[test]
fn cycles_rails_and_scenery() -> Result<(), FormatError> {
    let r = csv(
        "Structure.Rail(2) two.csv\nStructure.Rail(3) three.csv\nCycle.Rail(1) 2;3\nWith Track\n0,.RailStart 1;4;0;1,.Wall 1;L;3,.Dike 0;0;4,.Pole 1\n25,.Rail 1;6,.WallEnd 1,.FreeObj 1;7;2;3;90,.Form 0;R;1;2,.Crack 0;1;2\n50,.RailEnd 1;8,.DikeEnd 0\n75,.RailStart 1;9\n100,.RailEnd 1",
    )?;
    let id = RailId(1);
    assert_eq!(r.blocks[0].rails[&id].model, 2);
    assert_eq!(r.blocks[1].rails[&id].model, 3);
    assert_eq!(r.blocks[0].poles[&id].interval, 50.);
    assert!(r.blocks[1].walls.is_empty());
    assert_eq!(r.blocks[1].dikes[&RailId(0)].side, Side::Both);
    assert_eq!(r.blocks[1].objects.len(), 3);
    assert_eq!(r.secondary[&id].len(), 2);
    assert_eq!(r.secondary[&id][0].elements()[2].position.0.x, 8.);
    Ok(())
}
#[test]
fn station_and_departure_section() -> Result<(), FormatError> {
    let r = csv(
        "With Track\n0,.Sta A;B:9.1234;9.14;1;L;1;ATC;;3;125;;2\n10,.Stop -1;3;4;8\n15,.SectionS 4;0;2,.Beacon 7;-1;-1;99,.Tr 3;2;8\n50,.Signal -4;;2;-1\n100,.Station B;P;T;0;ATS",
    )?;
    let s = &r.stations[0];
    assert_eq!(s.arrival, Some(33154.));
    assert_eq!(s.stop_mode, StopMode::PlayerPass);
    assert_eq!(
        (s.dwell, s.passenger_ratio, s.timetable),
        (5., 1.25, Some(2))
    );
    assert_eq!(r.sections[0].departure, Some(0));
    assert_eq!(r.sections[0].aspects, [0, 2, 4]);
    assert_eq!(r.sections[1].aspects, [0, 2, 3, 4]);
    assert_eq!(r.sections[1].departure, None);
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e.kind, Event::StationEnd(0)) && e.delta == 14.)
    );
    assert!(r.events.iter().any(|e| matches!(
        e.kind,
        Event::Transponder {
            section: -1,
            data: 99,
            clip: false,
            ..
        }
    )));
    assert!(r.events.iter().any(|e| matches!(
        e.kind,
        Event::Transponder {
            section: 4,
            data: 8,
            clip: true,
            ..
        }
    )));
    Ok(())
}
#[test]
fn settings_sounds_markers_and_environment() -> Result<(), FormatError> {
    let r = csv(
        "Options.UnitOfSpeed 2\nRoute.Signal(3) 18\nTrain.Interval 300;-150;0\nTrain.Timetable(2).Day day.png\nTexture.Background(1) sky.png\nWith Track\n0,.Fog 20;100;1;2;3,.Rain 5,.Snow 7\n20,.AnnounceAll next.wav;36,.TextMarker Hello;-10;red,.POI 0;1;2;90;0;0;Here\n50,.CurveTransition 1",
    )?;
    assert_eq!(r.settings.intervals, [-150., 300.]);
    assert!((r.settings.signal_speeds[&3] - 10.).abs() < 1e-10);
    assert_eq!(r.settings.timetable_day[&2], "day.png");
    assert_eq!(r.settings.backgrounds[&1].file, "sky.png");
    assert_eq!(
        (r.blocks[1].geometry.rain, r.blocks[1].geometry.snow),
        (5, 7)
    );
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e.kind,Event::Sound{all:true,speed,..} if (speed-20.).abs()<1e-10))
    );
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e.kind, Event::MarkerEnd(_)) && e.delta == 5.)
    );
    assert_eq!(r.points[0].text, "Here");
    assert!(
        r.warnings
            .iter()
            .any(|w| w.message.to_lowercase().contains("curvetransition"))
    );
    Ok(())
}

#[test]
fn rw_station_form_and_signal_aliases() -> Result<(), FormatError> {
    let r = parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/train.rw"),
        "Line A\n[Signal]\n2=c.csv,glow.csv\n[Railway]\n100@Height(1)@Form(0,9,1,3)@Station(Test,8.1,8.12,1,ATC,go.wav)\n125@Stop(1,0,0,0)@Sig(0,,1,-1)\n150@Form(0,9X,0,2)",
        0,
    )?;
    assert_eq!(r.settings.comment, "Line A");
    assert_eq!(r.settings.signals[&2].glow.as_deref(), Some("glow.csv"));
    assert_eq!(r.blocks[0].height, 1.3);
    assert!(matches!(
        r.blocks[0].objects[0],
        Object::Form { other: -2, .. }
    ));
    assert!(matches!(
        r.blocks[2].objects[0],
        Object::Form { other: 9, .. }
    ));
    assert!(
        matches!(r.blocks[1].objects[0],Object::Signal{post:true,pose,..} if pose.offset.y==4.8)
    );
    assert_eq!(r.sections[0].aspects, [0, 4]);
    assert_eq!(r.stations[0].arrival, Some(8. * 3600. + 60.));
    assert_eq!(r.stations[0].departure_sound, "go.wav");
    assert_eq!(r.stations[0].stops[0].forward, 5.);
    assert_eq!(r.stations[0].kind, StationType::Terminal);
    Ok(())
}
#[test]
fn mixed_units_environment_and_initial_direction() -> Result<(), FormatError> {
    let r = csv(
        "Options.UnitOfLength 1000;2\nOptions.BlockLength 10\nOptions.StartingDirection 3;4\nOptions.CompatibleTransparencyMode 1\nOptions.EnableHacks 1\nTrain.Interval -2;34;60000\nRoute.Elevation 1:2\nRoute.Temperature 20\nRoute.Pressure 99\nRoute.LightDirection 90;0\nWith Track\n0,.Curve 0;-100,.Accuracy 8,.Adhesion -5\n10,.Curve 200;-140\n20,.Curve -200;-140",
    )?;
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(r.settings.config.interval.0, 20.);
    assert_eq!(r.settings.elevation, Some(1004.));
    assert_eq!(r.settings.kelvin, Some(293.15));
    assert_eq!(r.settings.pressure_pa, Some(99000.));
    assert!(r.settings.compatible_transparency);
    assert_eq!(r.settings.intervals, [-120., 120.]);
    assert!(r.settings.lighting.direction.is_some_and(|d| d.y == 1.));
    assert!((r.track.elements()[0].orientation.direction.x - 0.6).abs() < 1e-12);
    let g = r.blocks[0].geometry;
    assert_eq!((g.accuracy, g.adhesion, g.cant), (4., 1., 0.));
    assert_eq!(r.blocks[1].geometry.radius, 400.);
    assert_eq!(r.blocks[1].geometry.cant, 0.14);
    assert_eq!(r.blocks[2].geometry.cant, -0.14);
    Ok(())
}
#[test]
fn station_generated_beacons_and_default_poi() -> Result<(), FormatError> {
    let r = csv(
        "With Track\n0,.Sta Platform;;;0;R;0;ATC\n10,.Stop 1\n12,.Limit 65,.Pattern 0;45,.PLimit 100\n25,.SectionP 3;1;2,.ATSP,.ATSSn\n50,.Sta End;;;0;L;0;ATS\n60,.Stop -1",
    )?;
    for (kind, data) in [
        (-16777214, 12 * 4096 + 65),
        (-16777213, 12 * 4096 + 45),
        (-16777212, 100),
        (-16777215, 3),
        (3, 0),
        (0, 0),
    ] {
        assert!(
            r.events.iter().any(
                |e| matches!(e.kind,Event::Transponder{kind:k,data:d,..} if k==kind && d==data)
            ),
            "{kind}: {data}"
        );
    }
    assert!(r.sections[0].permissive);
    assert_eq!(r.sections[0].aspects, [3, 1, 2]);
    assert_eq!(r.points[0].pose.offset.to_array(), [2.5, 2.8]);
    assert_eq!(r.points[1].pose.offset.x, -2.5);
    Ok(())
}
#[test]
fn secondary_power_signals_and_audio() -> Result<(), FormatError> {
    let r = csv(
        "Train.Run(2) 5\nTrain.Flange(2) 4\nSignal(2).Load sig.animated\nWith Track\n0,.RailType 0;2,.RailStart 1;3;0;2;50,.RailAccuracy 1;3,.RailAdhesion 1;70,.PowerSupply 1;ThirdRail,.Switch 0;1;1;true;Cross;A;B\n25,.RailAnnounceAll 1;go.wav;36,.DopplerAll car.wav;2;3,.MicSound 1;2;3;4,.SigF 2;1;2;-1,.RailLimit 1;0,.RailBuffer 1;1\n50,.PowerSupplyEnd 1;2,.RailEnd 1;4",
    )?;
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let id = RailId(1);
    let power = &r.blocks[1].power[&(id, SupplyKind::ThirdRail)];
    assert_eq!((power.dc, power.volts, power.amps), (true, 750., 3000.));
    assert!(r.blocks[2].power.is_empty());
    assert_eq!(r.blocks[1].rails[&id].accuracy, 3.);
    assert!((r.blocks[1].rails[&id].joint.adhesion - 0.7).abs() < 1e-10);
    assert!(matches!(
        r.blocks[1].objects[0],
        Object::Signal {
            compatibility: false,
            section: 1,
            ..
        }
    ));
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e.kind, Event::RailSounds { run: 5, flange: 4 }))
    );
    assert!(r.events.iter().any(|e| matches!(
        e.kind,
        Event::Sound {
            rail: RailId(1),
            all: true,
            ..
        }
    )));
    assert!(r.events.iter().any(|e| matches!(
        e.kind,
        Event::Microphone {
            front: 4.,
            back: 3.,
            ..
        }
    )));
    assert!(r.events.iter().any(|e| matches!(
        e.kind,
        Event::Switch {
            initial: RailId(1),
            spring: Some(true),
            ..
        }
    )));
    Ok(())
}
#[test]
fn malformed_geometry_and_unknown_directives_are_reported() -> Result<(), FormatError> {
    for data in [
        "Options.BlockLength 0\n0",
        "0,1e300",
        "1e300",
        "With Track\n.Pitch 3",
    ] {
        assert!(csv(data).is_err(), "{data}");
    }
    let r = csv("0,Track.Future 3,Unknown.Command 7,Track.RailEnd 3")?;
    assert_eq!(r.commands.len(), 3);
    assert_eq!(r.warnings.len(), 3);
    Ok(())
}

#[test]
fn dynamic_environment_xml() -> Result<(), FormatError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/route/day.csv");
    let r = parse_route(
        &path,
        "Route.DynamicLight LIGHT.xml\nStructure.DynamicLight(2) light.xml\nTexture.Background(4) sky.xml\n0,Track.Back 4,Track.DynamicLight 2\n25",
        42,
    )?;
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let lights = &r.settings.light_sets[&i32::MAX];
    assert_eq!(lights.len(), 2);
    assert_eq!(lights[0].time, 21600.);
    assert_eq!(lights[0].lighting.ambient, Some([1, 2, 3]));
    assert_eq!(lights[0].lighting.directional, Some([100, 110, 120]));
    assert!(lights[0].lighting.direction.is_some_and(|d| d.y == 1.));
    assert_eq!(lights[1].cab, 130.);
    assert_eq!(
        lights[1].lighting.direction.map(|d| d.to_array()),
        Some([-1., -2., -3.])
    );
    assert_eq!(r.blocks[1].lighting.dynamic, Some(2));
    let frames = &r.settings.backgrounds[&4].frames;
    assert_eq!(frames[0].repetitions, 4.);
    assert_eq!(frames[0].transition_seconds, 0.8);
    assert_eq!(frames[1].mode, Transition::FadeOut);
    assert_eq!(frames[1].fog_distance, Some(500.));
    Ok(())
}

#[test]
fn route_matches_compiled_csharp_track_commands() -> Result<(), Box<dyn std::error::Error>> {
    let rows = include_str!("fixtures/route/geometry.txt")
        .lines()
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 6);
    for (mode, expected) in rows.as_chunks::<3>().0.iter().enumerate() {
        let src = include_str!("fixtures/route/geometry.csv");
        let r = csv(&format!("Options.CantBehavior {mode}\n{src}"))?;
        for (b, row) in r.blocks.iter().zip(expected) {
            let g = b.geometry;
            let values = row
                .split_whitespace()
                .map(str::parse)
                .collect::<Result<Vec<f64>, _>>()?;
            assert_eq!(
                values,
                [
                    g.pitch,
                    g.radius,
                    g.cant,
                    g.accuracy,
                    g.turn.ok_or("missing turn")?,
                    g.adhesion
                ]
            );
        }
    }
    Ok(())
}
#[test]
fn fitted_turns_preserve_original_block_deltas() -> Result<(), FormatError> {
    let r = csv("0,25,Track.Turn 1,33.75,Track.Beacon 2;-1;-1;1,50,68.25,Track.Brightness 32,75")?;
    let el = r.track.elements();
    assert!(el[10].start.0 < 50.);
    for (p, original, delta) in [(33.75, 5, 8.75), (68.25, 10, 18.25)] {
        let e = r
            .events
            .iter()
            .find(|e| e.position.0 == p)
            .ok_or_else(|| FormatError::Invalid("missing event".into()))?;
        let absolute = el[e.element.0].start.0 + e.delta;
        assert!((absolute - (el[original].start.0 + delta)).abs() < 1e-10);
        assert!(e.delta >= 0. && absolute < el[e.element.0 + 1].start.0);
    }
    Ok(())
}
#[test]
fn rail_restarts_preserve_incoming_pose_and_secondary_poi() -> Result<(), FormatError> {
    let r = csv(
        "With Track\n0,.RailStart 1;2,.Pole 1\n25,.RailEnd 1;4,.RailStart 1;8,.POI 1;2;1;0;0;0;Platform\n50,.RailEnd 1;10",
    )?;
    let spans = &r.secondary[&RailId(1)];
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].elements()[1].position.0.x, 4.);
    assert_eq!(spans[1].elements()[0].position.0.x, 8.);
    assert_eq!(r.points[0].pose.offset.x, 10.);
    let pole = &r.blocks[0].poles[&RailId(1)];
    assert!(pole.placed_at(openbve_math::TrackDistance(50.)));
    assert!(!pole.placed_at(openbve_math::TrackDistance(25.)));
    Ok(())
}
#[test]
fn unnamed_and_dummy_stations() -> Result<(), FormatError> {
    let r = csv("0,Track.Sta ;;;0;B,25,Track.Stop 1,50,Track.Sta ;;;0;0;1")?;
    assert_eq!(r.stations[0].name, "Station 1");
    assert!(r.stations[1].dummy);
    let r = parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/control.rw"),
        "[Railway]\n0@Station(,,,1,ATS)\n25",
        0,
    )?;
    assert!(r.stations[0].dummy);
    assert_eq!(r.stations[0].doors, Side::None);
    Ok(())
}

#[test]
fn fog_and_background_use_last_block_assignment() -> Result<(), FormatError> {
    let src =
        "With Track\n0,.Fog 50;200;1;2;3\n25,.Back 1,.Fog 10;5\n31,.Back 2,.Fog 20;90;4;5;6\n75";
    let legacy = csv(src)?;
    assert_eq!(legacy.blocks[2].fog, legacy.blocks[1].fog);
    let at_25: Vec<_> = legacy
        .events
        .iter()
        .filter(|e| e.position.0 == 25.)
        .collect();
    assert_eq!(at_25.len(), 2);
    assert!(at_25.iter().any(|e| matches!(e.kind, Event::Background(2))));
    assert!(at_25.iter().any(
        |e| matches!(e.kind,Event::Fog{target, fog:Some(Fog{color:[4,5,6],..})} if target.0==50.)
    ));
    let modern = csv(&format!("Options.FogBehavior 1\n{src}"))?;
    let targets: Vec<_> = modern
        .events
        .iter()
        .filter_map(|e| match e.kind {
            Event::Fog { target, .. } => Some(target.0),
            _ => None,
        })
        .collect();
    assert_eq!(targets, [0., 25.]);
    Ok(())
}

#[test]
fn jump_change_ends_and_missing_section_arguments() -> Result<(), FormatError> {
    let r = csv(
        "With Track\n0,.Sta Start,.Stop 0\n25,.Sta Reverse;;C,.Stop 0\n50,.Sta Next;P,.Stop 0\n75,.Sta Jump;;J:4:8.15,.Stop 0\n100,.Section,.Section 0;2.Track;4\n125,.Sta End;B,.Stop 0",
    )?;
    assert_eq!(r.stations[2].stop_mode, StopMode::AllStop);
    assert_eq!(r.stations[3].kind, StationType::Jump(4));
    assert_eq!(r.stations[3].departure, Some(29700.));
    assert_eq!(r.stations[4].stop_mode, StopMode::AllStop);
    assert_eq!(r.sections.len(), 1);
    assert_eq!(r.sections[0].aspects, [0, 2]);
    assert!(!r.warnings.is_empty());
    Ok(())
}

#[test]
fn fog_follows_camera_in_both_directions_and_clears_to_view_distance() -> Result<(), FormatError> {
    use openbve_math::TrackDistance;
    let src = "With Track\n0,.Fog 50;200;1;2;3\n50,.Fog 10;100;4;6;8\n100,.Fog 0;0\n150";
    let legacy = csv(src)?;
    let modern = csv(&format!("Options.FogBehavior 1\n{src}"))?;
    let first = Some(Fog {
        range: Some((50., 200.)),
        color: [1, 2, 3],
    });
    let half = Some(Fog {
        range: Some((30., 150.)),
        color: [2, 4, 5],
    });
    assert_eq!(legacy.fog_at(TrackDistance(50.), 600.), first);
    assert_eq!(legacy.fog_at(TrackDistance(62.5), 600.), half);
    assert_eq!(modern.fog_at(TrackDistance(25.), 600.), half);
    assert_eq!(
        modern
            .fog_at(TrackDistance(75.), 600.)
            .and_then(|f| f.range),
        Some((405., 850.))
    );
    assert_eq!(modern.fog_at(TrackDistance(100.), 600.), None);
    assert_eq!(legacy.fog_at(TrackDistance(129.), 600.), None);
    assert_eq!(modern.fog_at(TrackDistance(0.), 600.), first);
    assert_eq!(
        csv("With Track\n0\n100")?.fog_at(TrackDistance(25.), 600.),
        None
    );
    Ok(())
}

// Route.CsvRw/Namespaces/Track/Track.cs and ApplyRouteData.cs:1191-1233.
// A valid intermediate change or jump must survive station postprocessing.
#[test]
fn intermediate_departure_commands_keep_their_target_and_time() -> Result<(), FormatError> {
    for (code, kind) in [
        ("C:0.0015", StationType::ChangeEnds),
        ("J:3:0.0015", StationType::Jump(3)),
    ] {
        let r = csv(&format!(
            "With Track,0,.Sta First;;;;L,10,.Stop 0,50,.Sta Origin;0;{code};0;L;;;;10,100,.Stop 0,250,.Sta Next;;;;L,300,.Stop 0,450,.Sta Last;;;;L,500,.Stop 0,600"
        ))?;
        assert_eq!(r.stations.len(), 4);
        assert_eq!(r.stations[1].kind, kind);
        assert_eq!(r.stations[1].departure, Some(15.));
        assert_eq!(r.stations[1].doors, Side::Left);
        assert_eq!(r.stations[2].stops[0].position.0, 300.);
        assert_eq!(r.stations[3].stops[0].position.0, 500.);
    }
    Ok(())
}
