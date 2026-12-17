//! Analytical fixtures for OpenBveApi/Math/Vectors/Vector3.cs (Rotate, Cross),
//! OpenBveApi/World/Orientation3.cs and OpenBveApi/World/Transformations.cs.
//! Long-route and camera tests adapt Studio's spline_geometry.rs, camera.rs
//! and renderer.rs cases to a 150 km origin and native left-handed rendering.

#![forbid(unsafe_code)]

use std::f64::consts::{FRAC_PI_2, FRAC_PI_3, FRAC_PI_6, TAU};

use glam::{DVec3, Vec3};
use openbve_math::{
    BlockIndex, FloatingOrigin, Orientation64, Radians64, TrackDistance, WorldPos64, rotate,
};

fn close(actual: DVec3, expected: DVec3) {
    assert!(
        actual.distance(expected) < 1e-14,
        "{actual:?} vs {expected:?}"
    );
}

#[test]
fn vector3_rotate_and_cross_have_the_reference_signs() {
    let quarter = Radians64(FRAC_PI_2);
    close(rotate(DVec3::Z, DVec3::Y, quarter), DVec3::X);
    close(rotate(DVec3::Z, DVec3::X, quarter), DVec3::NEG_Y);
    close(rotate(DVec3::X, DVec3::Z, quarter), DVec3::Y);
    // A third-turn around the cube diagonal cycles X -> Y -> Z -> X.
    close(
        rotate(
            DVec3::new(2., 3., 5.),
            DVec3::ONE.normalize(),
            Radians64(TAU / 3.),
        ),
        DVec3::new(5., 2., 3.),
    );
    assert_eq!(DVec3::Z.cross(DVec3::X), DVec3::Y);
    assert_eq!(DVec3::X.cross(DVec3::Z), DVec3::NEG_Y);
}

#[test]
fn orientation3_default_and_track_element_use_opposite_y_axes() {
    // Inspect the literals in Vector3.cs. Up is -Y and Down is +Y.
    let point = DVec3::new(3., 4., -5.);
    assert_eq!(
        Orientation64::ORIENTATION3_DEFAULT.transform_vector(point),
        DVec3::new(3., -4., -5.)
    );
    assert_eq!(Orientation64::IDENTITY.transform_vector(point), point);
}

#[test]
fn positive_yaw_turns_right_pitch_climbs_and_roll_lowers_right() {
    let zero = Radians64(0.);
    let quarter = Radians64(FRAC_PI_2);
    let yaw = Orientation64::from_yaw_pitch_roll(quarter, zero, zero);
    close(yaw.direction, DVec3::X);
    close(yaw.side, DVec3::NEG_Z);
    let pitch = Orientation64::from_yaw_pitch_roll(zero, quarter, zero);
    close(pitch.direction, DVec3::Y);
    close(pitch.up, DVec3::NEG_Z);
    let roll = Orientation64::from_yaw_pitch_roll(zero, zero, quarter);
    close(roll.side, DVec3::NEG_Y);
    close(roll.up, DVec3::X);
}

#[test]
fn transformation_rotates_about_successive_local_axes() {
    // After yaw the side is -Z. Pitch lifts the new +X heading by 30
    // degrees. Roll mixes -Z and the pitched up vector by -60 degrees.
    let basis = Orientation64::from_yaw_pitch_roll(
        Radians64(FRAC_PI_2),
        Radians64(FRAC_PI_6),
        Radians64(FRAC_PI_3),
    );
    let s = 3_f64.sqrt() / 2.;
    close(basis.direction, DVec3::new(s, 0.5, 0.));
    close(basis.side, DVec3::new(s / 2., -0.75, -0.5));
    close(basis.up, DVec3::new(-0.25, s / 2., -s));
    close(basis.transform_vector(DVec3::Z), basis.direction);
    close(basis.direction.cross(basis.side), basis.up);
}

#[test]
fn basis_construction_removes_the_forward_component_of_up() -> Result<(), &'static str> {
    let basis = Orientation64::from_direction_up(DVec3::new(0., 3., 4.), DVec3::new(0., 11., -2.))
        .ok_or("valid frame rejected")?;
    close(basis.direction, DVec3::new(0., 0.6, 0.8));
    close(basis.up, DVec3::new(0., 0.8, -0.6));
    close(basis.side, DVec3::X);
    for invalid in [DVec3::ZERO, DVec3::Y, DVec3::NEG_Y, DVec3::NAN] {
        assert!(Orientation64::from_direction_up(invalid, DVec3::Y).is_none());
    }
    Ok(())
}

#[test]
fn route_partition_uses_distance_along_track() {
    for (metres, block) in [(0., 0), (999.999_999, 0), (1000., 1), (150_000., 150)] {
        assert_eq!(
            TrackDistance(metres).kilometre_block(),
            Some(BlockIndex(block))
        );
    }
    for invalid in [-0.1, f64::NAN, f64::INFINITY, f64::MAX] {
        assert_eq!(TrackDistance(invalid).kilometre_block(), None);
    }
}

#[test]
fn cab_positions_keep_fifty_micrometre_precision_at_150_km() {
    let camera = DVec3::new(107_123.000_37, 53.456_79, 150_000.);
    let frame = FloatingOrigin::new(WorldPos64(camera));
    let one_mm = camera + DVec3::Z * 0.001;
    assert_eq!(one_mm.as_vec3(), camera.as_vec3());
    assert!((frame.relative(WorldPos64(one_mm)).0.z - 0.001).abs() < 1e-9);
    for direction in [DVec3::Z, DVec3::NEG_X, DVec3::new(-1., 2., 3.).normalize()] {
        for decimetres in 1..=5000 {
            let delta = direction * (f64::from(decimetres) / 10.);
            let relative = frame.relative(WorldPos64(camera + delta));
            let error = relative.0.as_dvec3().distance(delta);
            assert!(error < 0.000_05, "error {error} m at {delta:?}");
        }
    }
}

#[test]
fn model_and_view_agree_for_camera_and_snapped_anchors() {
    let eye = WorldPos64(DVec3::new(61_000.125, 8.25, 150_000.375));
    let object = WorldPos64(eye.0 + DVec3::new(2., 1., -4.));
    let facing_right =
        Orientation64::from_yaw_pitch_roll(Radians64(FRAC_PI_2), Radians64(0.), Radians64(0.));
    for anchor in [eye, WorldPos64(eye.0.floor())] {
        let frame = FloatingOrigin::new(anchor);
        let view = frame.view_matrix(eye, facing_right);
        let model = frame.model_matrix(object, facing_right);
        assert_eq!(model.w_axis.truncate(), frame.relative(object).0);
        // Camera right is -Z, forward is +X. A local one metre advance
        // increases the object's depth from 2 m to 3 m.
        let p = (view * model).transform_point3(Vec3::Z);
        assert!(p.distance(Vec3::new(4., 1., 3.)) < 1e-6, "{p:?}");
    }
}
