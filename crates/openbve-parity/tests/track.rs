//! The adjacent fixtures/generate-track.ps1 compiles the numeric bodies of
//! ApplyRouteData, Track.SmoothTurns and TrackFollower.UpdateAbsolute directly
//! from the read-only C# snapshot. Cargo needs only the resulting text file.
//! Closed-form arc and 60 km tests adapt Studio bve-core/tests/spline_geometry.rs.

#![forbid(unsafe_code)]

use glam::{DVec2, DVec3};
use openbve_math::{
    BlockIndex, RailGauge, RailJoint, Track, TrackBlock, TrackConfig, TrackDistance, TrackError,
};
use std::{error::Error, fs, path::Path};

type Test = Result<(), Box<dyn Error>>;

fn route(scenario: u8, gauge: f64) -> Result<Track, TrackError> {
    let turns = scenario != 0;
    let blocks: Vec<_> = (0..if turns { 6 } else { 161 })
        .map(|i| {
            let (radius, cant) = match i {
                4.. if scenario == 2 => (-420., -0.09),
                20..60 => (500., 0.1),
                60..100 => (-650., -0.08),
                _ => (0., 0.),
            };
            TrackBlock {
                radius,
                cant,
                pitch: match i {
                    0..2 if scenario == 2 => 0.05,
                    _ if scenario == 2 => -0.03,
                    40..80 => 0.12,
                    80..120 => -0.09,
                    _ => 0.,
                },
                turn: match i {
                    2 if turns => Some(0.2),
                    4 if turns => Some(-0.17),
                    _ => None,
                },
                accuracy: if i < 60 { 2. } else { 3. },
                ..Default::default()
            }
        })
        .collect();
    Track::build(
        &blocks,
        TrackConfig {
            gauge: RailGauge(gauge),
            ..Default::default()
        },
    )
}

fn close(a: DVec3, b: DVec3, tolerance: f64) {
    assert!(
        a.distance(b) < tolerance,
        "{a:?} vs {b:?}, error {}",
        a.distance(b)
    );
}

#[test]
fn matches_compiled_csharp_follower_including_turn_smoothing_and_inaccuracy() -> Test {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/track.txt");
    let text = fs::read_to_string(file)?;
    let mut count = 0;
    for line in text.lines().filter(|s| !s.starts_with('#')) {
        let row = line
            .split_whitespace()
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(row.len(), 19);
        let track = route(row[0] as u8, row[1])?;
        let f = track.follow(TrackDistance(row[3]), row[2] != 0.)?;
        close(f.position.0, DVec3::from_slice(&row[4..7]), 1e-9);
        close(
            f.orientation.direction,
            DVec3::from_slice(&row[7..10]),
            1e-11,
        );
        close(f.orientation.up, DVec3::from_slice(&row[10..13]), 1e-11);
        close(f.orientation.side, DVec3::from_slice(&row[13..16]), 1e-11);
        assert!((f.cant - row[16]).abs() < 1e-13);
        assert!((f.cant_due_to_inaccuracy - row[17]).abs() < 1e-13);
        assert_eq!(f.pitch_per_mille, row[18]);
        count += 1;
    }
    assert_eq!(count, 45);
    Ok(())
}

#[test]
fn four_kilometre_centerline_and_cant_join_from_both_sides() -> Test {
    for gauge in [1.435, 1.067] {
        let track = route(0, gauge)?;
        assert_eq!(track.elements().len(), 161);
        for (i, pair) in track.elements().windows(2).enumerate() {
            let end = pair[0].geometry_at(TrackDistance(25.))?;
            close(end.0.0, pair[1].position.0, 1e-9);
            let joint = pair[1].start;
            let before = track.follow(TrackDistance(joint.0.next_down()), false)?;
            let after = track.follow(joint, false)?;
            assert_eq!(before.element, BlockIndex(i));
            assert_eq!(after.element, BlockIndex(i + 1));
            close(before.position.0, after.position.0, 1e-9);
            assert!((before.cant - after.cant).abs() < 1e-12);
            if pair[0].block.pitch == pair[1].block.pitch {
                close(end.1.direction, after.orientation.direction, 1e-12);
                close(before.banked_pose().1.up, after.banked_pose().1.up, 1e-12);
            }
        }
        let f = track.follow(TrackDistance(725.), false)?;
        let (raised, bank) = f.banked_pose();
        close(
            raised.0 + bank.side * (gauge * 0.5),
            f.position.0 + f.orientation.side * (gauge * 0.5),
            1e-10,
        );
        assert!(bank.side.y < 0.);
    }
    Ok(())
}

#[test]
fn mirrored_arcs_and_steep_grade_match_closed_form() -> Test {
    for radius in [500., -500.] {
        let block = TrackBlock {
            radius,
            pitch: 0.25,
            ..Default::default()
        };
        let track = Track::build(&[block; 5], TrackConfig::default())?;
        for distance in [0., 12.5, 50., 100.] {
            let s = distance / 1.0625_f64.sqrt();
            let yaw = s / radius;
            let f = track.follow(TrackDistance(distance), false)?;
            close(
                f.position.0,
                DVec3::new(radius * (1. - yaw.cos()), 0.25 * s, radius * yaw.sin()),
                1e-9,
            );
            close(
                f.orientation.direction,
                DVec3::new(yaw.sin(), 0.25, yaw.cos()).normalize(),
                1e-13,
            );
        }
    }
    Ok(())
}

#[test]
fn absolute_lookup_keeps_millimetres_at_sixty_kilometres() -> Test {
    let track = Track::build(&vec![TrackBlock::default(); 2401], TrackConfig::default())?;
    let f = track.follow(TrackDistance(50_000.001), false)?;
    let g = track.follow(TrackDistance(50_000.), false)?;
    assert!((f.position.0.z - g.position.0.z - 0.001).abs() < 1e-11);
    assert_eq!(f.position.0.z as f32, g.position.0.z as f32);
    Ok(())
}

#[test]
fn secondary_chords_use_both_block_headings_and_independent_offsets() -> Test {
    let block = TrackBlock {
        radius: 50.,
        ..Default::default()
    };
    let blocks = [
        block,
        TrackBlock {
            turn: Some(1.),
            ..Default::default()
        },
    ];
    let track = Track::build(&blocks, TrackConfig::default())?;
    let rails = [
        RailJoint {
            start: DVec2::new(2., 1.),
            ..Default::default()
        },
        RailJoint {
            end: DVec2::new(4., 3.),
            start: DVec2::new(-1., 0.),
            ..Default::default()
        },
    ];
    let secondary = track.secondary_rail(BlockIndex(0), &rails, RailGauge(1.067))?;
    let side = |a: f64| DVec3::new(a.cos(), 0., -a.sin());
    let near = side(0.25) * 2. + DVec3::Y;
    let origin = DVec3::new(50. * (1. - 0.5_f64.cos()), 0., 50. * 0.5_f64.sin());
    let next_side = side(0.5 + std::f64::consts::FRAC_PI_4);
    let far = origin + next_side * 4. + DVec3::Y * 3.;
    let segment = secondary.elements()[0];
    close(segment.position.0, near, 1e-12);
    close(
        segment.orientation.direction,
        (far - near).normalize(),
        1e-12,
    );
    close(segment.chord_point(0.5)?.0, (near + far) * 0.5, 1e-12);
    close(
        secondary.elements()[1].position.0,
        origin - next_side,
        1e-12,
    );
    // Follower advances by nominal distance along the unit chord, while
    // rail mesh endpoints interpolate by fraction of the actual chord.
    close(
        secondary.follow(TrackDistance(10.), false)?.position.0,
        near + 10. * (far - near).normalize(),
        1e-12,
    );
    Ok(())
}

#[test]
fn turn_ratio_initial_heading_and_adhesion_are_block_local() -> Test {
    let blocks = [
        TrackBlock {
            turn: Some(1.),
            adhesion: 0.8,
            rain: 7,
            snow: 2,
            ..Default::default()
        },
        TrackBlock::default(),
    ];
    let config = TrackConfig {
        interval: TrackDistance(5.),
        first_block: BlockIndex(3),
        starting_direction: DVec2::new(2., 0.),
        ..Default::default()
    };
    let track = Track::build(&blocks, config)?;
    let f = track.follow(TrackDistance(17.), false)?;
    let direction = DVec3::new(1., 0., -1.).normalize();
    close(f.position.0, 2. * direction, 1e-12);
    assert_eq!((f.adhesion, f.rain, f.snow), (0.8, 7, 2));
    assert_eq!(track.follow(TrackDistance(20.), false)?.adhesion, 1.);
    assert!(track.follow(TrackDistance(f64::NAN), false).is_err());
    Ok(())
}

#[test]
fn explicit_zero_turn_still_subdivides_the_route() -> Test {
    let mut blocks = [TrackBlock::default(); 3];
    blocks[1].turn = Some(0.);
    let track = Track::build(&blocks, TrackConfig::default())?;
    assert_eq!(track.elements().len(), 11);
    for (i, e) in track.elements().iter().enumerate() {
        assert_eq!(e.start, TrackDistance(i as f64 * 5.));
        assert_eq!(e.position.0, DVec3::Z * e.start.0);
    }
    Ok(())
}

#[test]
fn invalid_geometry_is_reported_before_sampling() {
    let block = TrackBlock::default();
    assert!(Track::build(&[], TrackConfig::default()).is_err());
    for config in [
        TrackConfig {
            interval: TrackDistance(0.),
            ..Default::default()
        },
        TrackConfig {
            starting_direction: DVec2::ZERO,
            ..Default::default()
        },
        TrackConfig {
            gauge: RailGauge(-1.),
            ..Default::default()
        },
    ] {
        assert!(Track::build(&[block], config).is_err());
    }
    assert!(
        Track::build(
            &[TrackBlock {
                pitch: f64::NAN,
                ..block
            }],
            TrackConfig::default()
        )
        .is_err()
    );
}
