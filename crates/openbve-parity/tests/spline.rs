//! Analytic centerlines independent of the CSV/RW follower fixtures.
//! The constant-radius case adapts Studio's bve-core/tests/spline_geometry.rs.

#![forbid(unsafe_code)]

use std::f64::consts::{FRAC_PI_2, PI};

use glam::DVec3;
use openbve_math::{
    Clothoid, CubicSpline, Curvature, Radians64, SplineError, TrackDistance, WorldPos64,
};

fn check(actual: DVec3, expected: DVec3) {
    assert!(
        actual.distance(expected) < 1e-11,
        "{actual:?} vs {expected:?}"
    );
}

#[test]
fn cubic_reproduces_polynomial_and_endpoint_tangents() -> Result<(), SplineError> {
    let origin = DVec3::new(1., -4., 150_000.);
    let segment = CubicSpline {
        start: WorldPos64(origin),
        end: WorldPos64(origin + DVec3::new(10., 2., 100.)),
        start_tangent: DVec3::Z,
        end_tangent: DVec3::new(0., 0.04, 1.),
        span: TrackDistance(100.),
    };
    for t in [0., 0.25, 0.5, 0.75, 1.] {
        // x = 10(3t² - 2t³), y = 2t², z = 100t
        let sample = segment.sample(TrackDistance(100. * t))?;
        let offset = DVec3::new(10. * t * t * (3. - 2. * t), 2. * t * t, 100. * t);
        let tangent = DVec3::new(0.6 * t * (1. - t), 0.04 * t, 1.);
        check(sample.position.0, origin + offset);
        check(sample.direction, tangent.normalize());
    }
    // Adding the entire displacement to a distant origin would round
    // away part of this endpoint, leaving a seam at the next segment.
    let returning = CubicSpline {
        end: WorldPos64(DVec3::new(1., 2., 0.1)),
        ..segment
    };
    assert_eq!(returning.sample(returning.span)?.position, returning.end);
    Ok(())
}

fn spiral() -> Clothoid {
    Clothoid {
        start: WorldPos64(DVec3::ZERO),
        yaw: Radians64(0.),
        start_curvature: Curvature(0.),
        end_curvature: Curvature(PI / 100.),
        length: TrackDistance(100.),
    }
}

#[test]
fn clothoid_follows_fresnel_integrals_and_mirrors_left() -> Result<(), SplineError> {
    // For t = s/100 the heading is pi*t²/2. Integrate the Maclaurin
    // series of sin(pi*t²/2) and cos(pi*t²/2) term by term from 0 to t.
    let cases = [
        (0., 0., 0., 0.),
        (50., 6.473_243_285_999_927, 49.234_422_587_144_635, PI / 8.),
        (
            100.,
            43.825_914_739_035_476,
            77.989_340_037_682_27,
            FRAC_PI_2,
        ),
    ];
    for sign in [-1., 1.] {
        let curve = Clothoid {
            end_curvature: Curvature(sign * PI / 100.),
            ..spiral()
        };
        for (s, x, z, yaw) in cases {
            let point = curve.sample(TrackDistance(s))?;
            check(point.position.0, DVec3::new(sign * x, 0., z));
            check(point.direction, DVec3::new(sign * yaw.sin(), 0., yaw.cos()));
        }
    }
    Ok(())
}

#[test]
fn splitting_at_an_inflection_preserves_endpoint_and_heading() -> Result<(), SplineError> {
    let curve = Clothoid {
        start_curvature: Curvature(-PI / 100.),
        yaw: Radians64(PI / 4.),
        ..spiral()
    };
    let midpoint = curve.sample(TrackDistance(50.))?;
    check(midpoint.direction, DVec3::Z);
    let resumed = Clothoid {
        start: midpoint.position,
        length: TrackDistance(50.),
        ..spiral()
    };
    let end = curve.sample(curve.length)?;
    let second = resumed.sample(resumed.length)?;
    check(end.position.0, second.position.0);
    check(end.direction, second.direction);
    Ok(())
}

#[test]
fn constant_curvature_includes_the_straight_limit() -> Result<(), SplineError> {
    let straight = Clothoid {
        end_curvature: Curvature(0.),
        yaw: Radians64(FRAC_PI_2),
        ..spiral()
    };
    check(
        straight.sample(straight.length)?.position.0,
        100. * DVec3::X,
    );
    let curve = Clothoid {
        start_curvature: Curvature(1. / 500.),
        end_curvature: Curvature(1. / 500.),
        ..spiral()
    };
    let end = curve.sample(curve.length)?;
    let (sin, cos) = 0.2_f64.sin_cos();
    check(end.position.0, 500. * DVec3::new(1. - cos, 0., sin));
    check(end.direction, DVec3::new(sin, 0., cos));
    Ok(())
}

#[test]
fn invalid_and_excessive_queries_fail_explicitly() {
    let stationary = CubicSpline {
        start: WorldPos64::default(),
        end: WorldPos64::default(),
        start_tangent: DVec3::ZERO,
        end_tangent: DVec3::ZERO,
        span: TrackDistance(1.),
    };
    assert_eq!(
        stationary.sample(TrackDistance(0.5)),
        Err(SplineError::Stationary)
    );
    for s in [-0.1, 101., f64::NAN] {
        assert_eq!(
            spiral().sample(TrackDistance(s)),
            Err(SplineError::OutOfBounds)
        );
    }
    let invalid = Clothoid {
        length: TrackDistance(0.),
        ..spiral()
    };
    assert_eq!(
        invalid.sample(TrackDistance(0.)),
        Err(SplineError::InvalidSpan)
    );
    let extreme = Clothoid {
        end_curvature: Curvature(1e10),
        ..spiral()
    };
    assert_eq!(
        extreme.sample(extreme.length),
        Err(SplineError::ExcessiveTurn)
    );
}
