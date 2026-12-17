//! Golden vectors from `reference/OpenBVE-master/source/`. For the numeric
//! fixtures, PowerShell Add-Type compiled the original methods from
//! `OpenBveApi/Routes/Track.cs` (37–105) and statements from
//! `TrainManager/Car/CarBase.cs` (940–975, 977, 1114–1115), substituting
//! plain fields for host, axle and car references. The block conversion and
//! Hermite cases use hand-worked results from the source cited by the math crate.

#![forbid(unsafe_code)]

use std::time::Duration;

use glam::DVec3;
use openbve_math::{
    CantBehavior, CantSpring, Orientation64, Radians64, RailGauge, TrackDistance, TrackInaccuracy,
    WorldPos64, block_to_point_cant, cant_tangents, effective_cant, inaccuracy_at,
    interpolate_cant, pivot_axles, pivot_cant,
};

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 2e-14, "{actual} vs {expected}");
}

#[test]
fn curve_cant_signs_follow_radius_and_options_including_straights() {
    // Extends the mirrored-arc cases in Studio bve-core/tests/spline_geometry.rs.
    for (radius, unsigned, signed) in [
        (500.0, 0.12, -0.12),
        (-300.0, -0.12, 0.12),
        (0.0, 0.0, -0.12),
        (-0.0, 0.0, -0.12),
    ] {
        close(
            effective_cant(radius, -120.0, CantBehavior::Unsigned),
            unsigned,
        );
        close(effective_cant(radius, -120.0, CantBehavior::Signed), signed);
    }
}

#[test]
fn point_conversion_only_uses_the_original_adjacent_blocks() {
    let mut cants = [0.0, 0.1, 0.04, 0.0, 0.0, -0.1, 0.06, 0.12, -0.12];
    block_to_point_cant(&mut cants);
    let expected = [0.0, 0.1, 0.1, 0.04, 0.0, -0.1, -0.02, 0.12, 0.0];
    for (actual, golden) in cants.into_iter().zip(expected) {
        close(actual, golden);
    }
}

#[test]
fn cant_tangents_preserve_the_reference_limiter_and_plateaus() {
    assert!(cant_tangents(&[]).is_empty());
    assert_eq!(cant_tangents(&[0.12]), [0.0]);
    let tangents = cant_tangents(&[0.0, 0.1, 0.101, -0.08, -0.08, 0.0]);
    let expected = [
        0.1,
        0.0014680225666171753,
        -0.002616277841495956,
        0.0,
        0.0,
        0.08,
    ];
    assert_eq!(tangents.len(), expected.len());
    for (actual, golden) in tangents.into_iter().zip(expected) {
        close(actual, golden);
    }
}

#[test]
fn follower_cubic_clamps_progress_and_uses_tangents_per_interval() {
    // At t = 1/4 the four basis weights are 54, 9, 10, -3 over 64.
    let sample = |t| interpolate_cant(0.02, 0.12, 0.04, -0.02, t);
    close(sample(-0.01), 0.02);
    close(sample(0.25), 0.0421875);
    close(sample(1.01), 0.12);
}

#[test]
fn track_inaccuracy_blends_outputs_at_the_same_absolute_distance() {
    let position = TrackDistance(143.75);
    let sample = inaccuracy_at(position, RailGauge(1.435), 2.0, 3.0, 0.75);
    close(sample.lateral, 0.0005830527317097042);
    close(sample.vertical, 0.006419363179087953);
    close(sample.cant, -0.003232791098231083);
    let sample = inaccuracy_at(position, RailGauge(1.067), 0.0, 4.0, 0.25);
    close(sample.lateral, 0.0025180336373644458);
    close(sample.vertical, -0.0014653413877451307);
    close(sample.cant, 0.0040399535432838205);
    assert_eq!(
        inaccuracy_at(position, RailGauge(1.435), -1.0, 2.0, -0.01),
        TrackInaccuracy::default()
    );
}

#[test]
fn gauge_pivot_keeps_the_low_rail_fixed_on_both_curve_signs() {
    let start = WorldPos64(DVec3::new(2.0, -3.0, 4.0));
    let pitched = Orientation64 {
        direction: DVec3::new(0.8, 0.6, 0.0),
        side: DVec3::NEG_Z,
        up: DVec3::new(-0.6, 0.8, 0.0),
    };
    for gauge in [RailGauge(1.435), RailGauge(1.067)] {
        for cant in [-0.12_f64, 0.0, 0.1] {
            let (center, basis) = pivot_cant(start, pitched, gauge, cant);
            let half = cant.signum() * gauge.0 * 0.5;
            let low = center.0 + basis.side * half;
            close(low.distance(start.0 + pitched.side * half), 0.0);
            close(basis.side.dot(pitched.up), -(cant / gauge.0).atan().sin());
            close(
                (center.0 - start.0).dot(pitched.up),
                (half * (cant / gauge.0).atan().sin()).abs(),
            );
            close(basis.direction.cross(basis.side).distance(basis.up), 0.0);
        }
    }
}

#[test]
fn unequal_axle_cant_uses_angular_mean_before_gauge_conversion() {
    let (center, basis) = pivot_axles(
        WorldPos64(DVec3::ZERO),
        Orientation64::IDENTITY,
        RailGauge(1.067),
        0.1,
        -0.04,
        Radians64(0.0),
    );
    close(center.0.x, 0.00020869944826610402);
    close(center.0.y, 0.014921084271602285);
    close(basis.up.x.atan2(basis.up.y), 0.027971940453361044);
}

#[test]
fn spring_decay_and_derailment_acceleration_match_carbase() {
    let mut spring = CantSpring {
        shake_direction: -1.2,
        ..Default::default()
    };
    let tick = Duration::from_millis(50);
    for _ in 0..20 {
        spring.step(tick, false);
    }
    close(spring.angle.0, -0.0018393029674929212);
    close(spring.shake_direction, -0.22522490811389365);
    close(spring.angular_speed, -0.002374686123401195);
    spring.step(tick, true);
    close(spring.angle.0, 0.02616696272633702);
    close(spring.shake_direction, -0.19768859515214804);
    close(spring.angular_speed, 0.5601253138765988);
    let (center, basis) = pivot_axles(
        WorldPos64(DVec3::ZERO),
        Orientation64::IDENTITY,
        RailGauge(1.067),
        0.1,
        -0.04,
        spring.angle,
    );
    close(center.0.x, 0.0007816588588867095);
    close(center.0.y, 0.028868997416960036);
    close(basis.up.x.atan2(basis.up.y), 0.054138903179698064);
}

#[test]
fn spring_damping_stops_at_zero_without_reversing() {
    let mut spring = CantSpring {
        angle: Radians64(0.013),
        shake_direction: 0.01,
        angular_speed: 0.001,
    };
    spring.step(Duration::from_millis(50), false);
    assert_eq!(spring.shake_direction, 0.0);
    assert_eq!(spring.angular_speed, 0.0);
    assert_eq!(spring.angle, Radians64(0.013));
}
