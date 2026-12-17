//! Analytical clip-space fixtures for the new camera convention. The legacy
//! OpenGL corners in `reference/OpenBVE-master/source/LibRender2/Shadows/FrustumUtils.cs`
//! use -1 for minimum depth. The corresponding minimum here is zero.
//! Slab cases adapted from Studio's `crates/bve-editor/src/{geom,bvh}.rs`.

#![forbid(unsafe_code)]

use glam::{DVec3, Mat4, Vec3, Vec3A};
use openbve_math::{
    Aabb32, Aabb64, BoundingSphere, Classification, DepthMode, FloatingOrigin, Frustum,
    ProjectionError, Radians64, Ray64, WorldPos64, orthographic_lh, perspective_lh,
};
use std::f64::consts::FRAC_PI_2;

const MODES: [DepthMode; 2] = [DepthMode::ReverseZ, DepthMode::StandardZ];

#[test]
fn left_handed_depth_endpoints_and_midpoints() -> Result<(), ProjectionError> {
    assert_eq!(DepthMode::default(), DepthMode::ReverseZ);
    for depth in MODES {
        let p = perspective_lh(Radians64(FRAC_PI_2), 2., 1., 16., depth)?;
        let o = orthographic_lh(-5., 3., -1., 3., 1., 16., depth)?;
        // For perspective at z=4 the normalized standard depth is
        // 16/15 * (1 - 1/4) = 0.8. For orthographic it is (4-1)/15.
        for (projection, middle) in [(p, 0.8), (o, 0.2)] {
            for (z, standard) in [(1., 0.), (4., middle), (16., 1.)] {
                let actual = projection.project_point3(Vec3::Z * z).z;
                let expected = match depth {
                    DepthMode::ReverseZ => 1. - standard,
                    DepthMode::StandardZ => standard,
                };
                assert!(
                    (actual - expected).abs() < 2e-6,
                    "{depth:?} z={z}: {actual}"
                );
            }
        }
        assert_eq!(
            p.project_point3(Vec3::new(8., 4., 4.)).truncate(),
            glam::Vec2::ONE
        );
        assert_eq!(
            o.project_point3(Vec3::new(3., 3., 4.)).truncate(),
            glam::Vec2::ONE
        );
    }
    Ok(())
}

#[test]
fn points_boxes_and_spheres_on_both_sides_of_every_plane() -> Result<(), ProjectionError> {
    for depth in MODES {
        // At z=4 a vertical 90 degree lens with aspect 2 spans x=±8 and y=±4.
        for projection in [
            perspective_lh(Radians64(FRAC_PI_2), 2., 1., 16., depth)?,
            orthographic_lh(-8., 8., -4., 4., 1., 16., depth)?,
        ] {
            let frustum = Frustum::from_view_projection(projection)?;
            for (edge, outward) in [
                (Vec3A::Z, Vec3A::NEG_Z),
                (16. * Vec3A::Z, Vec3A::Z),
                (Vec3A::new(-8., 0., 4.), Vec3A::NEG_X),
                (Vec3A::new(8., 0., 4.), Vec3A::X),
                (Vec3A::new(0., -4., 4.), Vec3A::NEG_Y),
                (Vec3A::new(0., 4., 4.), Vec3A::Y),
            ] {
                for (delta, expected) in [
                    (-0.001, Classification::Inside),
                    (0., Classification::Intersecting),
                    (0.001, Classification::Outside),
                ] {
                    let center = edge + outward * delta;
                    let bounds = Aabb32::from_center_half(center, Vec3A::splat(0.0002));
                    let sphere = BoundingSphere {
                        center,
                        radius: 0.0002,
                    };
                    let case = (depth, edge, delta);
                    assert_eq!(frustum.classify_aabb(bounds), expected, "{case:?}");
                    assert_eq!(frustum.classify_sphere(sphere), expected, "{case:?}");
                    if delta != 0. {
                        assert_eq!(frustum.contains_point(center), delta < 0., "{case:?}");
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn extraction_uses_rows_of_combined_view_projection() -> Result<(), ProjectionError> {
    let eye = Vec3::new(30., 6., -10.);
    let view = Mat4::from_rotation_y(-std::f32::consts::FRAC_PI_2) * Mat4::from_translation(-eye);
    for mode in MODES {
        let vp = perspective_lh(Radians64(FRAC_PI_2), 1., 1., 20., mode)? * view;
        let f = Frustum::from_view_projection(vp)?;
        for x in [-8., 0.5, 2., 19., 21.] {
            for y in [-10., -1., 0., 5.] {
                for z in [-4., 0., 7.] {
                    let point = eye + Vec3::new(x, y, z);
                    let clip = vp * point.extend(1.);
                    let visible = clip.x.abs() <= clip.w
                        && clip.y.abs() <= clip.w
                        && clip.z >= 0.
                        && clip.z <= clip.w;
                    assert_eq!(
                        f.contains_point(point.into()),
                        visible,
                        "{mode:?} {point:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn reverse_z_preserves_the_far_plane_on_long_corridors() -> Result<(), ProjectionError> {
    let p = perspective_lh(
        Radians64(FRAC_PI_2),
        1.,
        0.05,
        150_000.,
        DepthMode::ReverseZ,
    )?;
    let f = Frustum::from_view_projection(p)?;
    assert!(f.contains_point(Vec3A::Z * 149_999.));
    assert!(!f.contains_point(Vec3A::Z * 150_001.));

    // The standard depth scale rounds to one at this ratio. A finite
    // six-plane projection cannot silently degrade to five planes.
    let collapsed = perspective_lh(Radians64(1.), 1., 0.001, 150_000., DepthMode::StandardZ);
    assert_eq!(collapsed, Err(ProjectionError::DegenerateFrustum));
    Ok(())
}

#[test]
fn invalid_projection_inputs_are_rejected() {
    let depth = DepthMode::default();
    for fov in [0., std::f64::consts::PI, f64::NAN] {
        assert!(perspective_lh(Radians64(fov), 2., 1., 16., depth).is_err());
    }
    for (near, far) in [(0., 3.), (3., 2.), (3., 3.), (1., f64::INFINITY)] {
        assert!(perspective_lh(Radians64(FRAC_PI_2), 2., near, far, depth).is_err());
    }
    assert!(orthographic_lh(0., 0., -1., 1., 1., 3., depth).is_err());
    assert!(Frustum::from_view_projection(Mat4::ZERO).is_err());
}

#[test]
fn shallow_rays_and_clipped_intervals_use_forward_distance() -> Result<(), &'static str> {
    let bounds = Aabb64::from_corners(
        WorldPos64(DVec3::new(1e-9, -1., 10_000.)),
        WorldPos64(DVec3::new(2., 1., 20_000.)),
    );
    let ray =
        Ray64::new(WorldPos64(DVec3::ZERO), DVec3::new(2e-13, 0., 1.)).ok_or("invalid test ray")?;
    assert_eq!(bounds.intersects_ray(ray, 0., f64::INFINITY), Some(10_000.));
    assert_eq!(bounds.intersects_ray(ray, 12_345., 20_000.), Some(12_345.));
    assert_eq!(bounds.intersects_ray(ray, 0., 9999.), None);
    assert_eq!(bounds.intersects_ray(ray, 20_001., f64::INFINITY), None);
    assert_eq!(bounds.intersects_ray(ray, 0., f64::NAN), None);
    Ok(())
}

#[test]
fn world_bounds_preserve_small_offsets_and_grazing_ray_hits() -> Result<(), &'static str> {
    let anchor = WorldPos64(DVec3::splat(150_000.));
    let origin = FloatingOrigin { anchor };
    let bounds = Aabb64::from_corners(WorldPos64(anchor.0 + DVec3::splat(2.)), anchor);
    let relative = bounds.relative(origin);
    assert_eq!(relative.min, Vec3A::ZERO);
    assert_eq!(relative.max, Vec3A::splat(2.));
    assert_eq!(relative.center(), Vec3A::ONE);
    assert_eq!(relative.half_extents(), Vec3A::ONE);
    let cast = |offset, direction| -> Result<_, &'static str> {
        let ray = Ray64::new(WorldPos64(anchor.0 + offset), direction).ok_or("invalid test ray")?;
        Ok(bounds.intersects_ray(ray, 0., 10.))
    };
    assert_eq!(cast(DVec3::ONE, DVec3::X)?, Some(0.));
    assert_eq!(cast(DVec3::new(-5., 2., 1.), DVec3::X * 3.)?, Some(5.));
    assert_eq!(cast(DVec3::new(-5., 2.000_001, 1.), DVec3::X)?, None);
    assert_eq!(cast(DVec3::new(1., 1., 5.), DVec3::NEG_Z)?, Some(3.));
    assert_eq!(cast(DVec3::new(1., 1., 5.), DVec3::Z)?, None);
    assert!(Ray64::new(anchor, DVec3::ZERO).is_none());
    let tiny = Aabb64::from_corners(anchor, WorldPos64(anchor.0 + DVec3::splat(0.0001)));
    assert!(
        tiny.relative(origin)
            .max
            .abs_diff_eq(Vec3A::splat(0.0001), 1e-9)
    );
    Ok(())
}
