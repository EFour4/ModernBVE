//! Four forward-frustum shadow maps and screen-space lighting. Coordinates
//! follow the engine's +Z-forward, reverse-Z convention. The light vector
//! points toward the sun, so the closest caster has the largest depth.

use crate::{Camera, RenderError};
use glam::{DMat4, DVec3, DVec4, Vec3};

pub(super) const SHADOWS: &str = include_str!("shadows.wgsl");
pub(super) const WGSL: &str = include_str!("fallback.wgsl");

#[cfg(all(test, windows))]
mod golden;

// LibRender2/Shadows/CascadedShadowCaster.cs:15-23, FrustumUtils.cs:44-57.

const DEPTH_MARGIN: f64 = 40.;
// FrustumUtils.GetStableRadius applies the literal 785398 microradians.
const MIN_FOV: f64 = 785_398. / 1_000_000.;

fn split(near: f64, far: f64, i: u32, count: u32) -> f64 {
    let t = f64::from(i) / f64::from(count);
    let linear = near + (far - near) * t;
    if near <= 0. {
        return linear;
    }
    let logarithmic = near * (far / near).powf(t);
    0.75 * logarithmic + 0.25 * linear
}

/// Camera forward and perspective flag, then four column-major UVZ
/// matrices with their forward split distances and normalized depth bias.
pub(super) fn prepare(
    camera: Camera,
    sun: Vec3,
    resolution: u32,
    settings: crate::Shadows,
) -> Result<Vec<u32>, RenderError> {
    use RenderError::Invalid;
    if !(16..=4096).contains(&resolution) {
        return Err(Invalid("shadow resolution"));
    }
    let limit = f64::from(settings.reach.clamp(1., 10000.));
    let sun = sun
        .as_dvec3()
        .try_normalize()
        .ok_or(Invalid("sun direction"))?;
    let up = if sun.y.abs() < 0.99 {
        DVec3::Y
    } else {
        DVec3::X
    };
    let x = up.cross(sun).normalize();
    let y = sun.cross(x);
    let eye = camera.eye.position.0;
    let forward = camera.eye.orientation.direction;
    let p = camera.projection.as_dmat4();
    let perspective = p.z_axis.w != 0.;
    // Solve z_ndc=(a*z+b)/(c*z+d) at both clip planes. The same
    // equations handle orthographic views and infinite reverse Z.
    let zero = if p.z_axis.z == 0. {
        limit
    } else {
        -p.w_axis.z / p.z_axis.z
    };
    let one = (p.w_axis.w - p.w_axis.z) / (p.z_axis.z - p.z_axis.w);
    let near = zero.min(one).max(0.);
    let far = zero.max(one).min(limit);
    if !p.is_finite() || far <= near || p.x_axis.x == 0. || p.y_axis.y == 0. {
        return Err(Invalid("shadow projection"));
    }

    let mut words = Vec::with_capacity(76);
    words.extend(forward.as_vec3().to_array().map(f32::to_bits));
    words.push(u32::from(perspective));
    // orthographic_lh accepts an off-centre viewing rectangle.
    let offset = camera.eye.orientation.side * (-p.w_axis.x / p.x_axis.x)
        + camera.eye.orientation.up * (-p.w_axis.y / p.y_axis.y);
    let mut start = 0.;
    let count = u32::from(settings.count.clamp(1, 4));
    for i in 1..=count {
        let end = split(near, far, i, count);
        let middle = (start + end) * 0.5;
        let center = forward * middle + offset;
        // FrustumUtils.GetStableRadius: use the far corner and a 45
        // degree minimum vertical field to prevent clipping during zoom.
        let size = if perspective {
            end * p.y_axis.y.recip().abs().max((MIN_FOV * 0.5).tan())
        } else {
            p.y_axis.y.recip().abs()
        };
        let width = size * (p.y_axis.y / p.x_axis.x).abs();
        let radius = DVec3::new(width, size, end - middle).length();
        let texel = radius * 2. / f64::from(resolution);
        let range = 2. * (radius + DEPTH_MARGIN);
        // Snap in absolute light space *before* converting back to
        // camera-relative coordinates. Rounding in f32 loses the phase
        // of the texel grid on long routes.
        let row = |axis: DVec3| {
            let grid = (axis.dot(eye + center) / texel).round_ties_even() * texel;
            axis.extend(axis.dot(eye) - grid) / (2. * radius) + DVec4::W * 0.5
        };
        let z = sun.extend(-sun.dot(center)) / range + DVec4::W * 0.5;
        let matrix = DMat4::from_rows(row(x), row(y), z, DVec4::W).as_mat4();
        if !matrix.is_finite() {
            return Err(Invalid("shadow matrix"));
        }
        words.extend(matrix.to_cols_array().map(f32::to_bits));
        words.extend([end as f32, (texel / range) as f32].map(f32::to_bits));
        start = end;
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pose;
    use glam::{Mat4, Vec4};
    use openbve_math::{Orientation64, WorldPos64};

    fn camera() -> Camera {
        Camera {
            eye: Pose {
                position: WorldPos64(DVec3::ZERO),
                orientation: Orientation64::IDENTITY,
            },
            // 90 degree, infinite reverse Z, near plane 0.1 m.
            projection: Mat4::from_cols(Vec4::X, Vec4::Y, Vec4::W, Vec4::Z * 0.1),
            extent: [640, 640],
        }
    }

    fn matrix(words: &[u32], cascade: usize) -> Mat4 {
        Mat4::from_cols_array(&std::array::from_fn(|i| {
            f32::from_bits(words[4 + 18 * cascade + i])
        }))
    }

    #[test]
    fn pssm_matches_frustum_utils_and_caster_bias() -> Result<(), RenderError> {
        // FrustumUtils.ComputeSplitDistances(4, 0.1, 400, 0.75).
        let expected = [
            25.615203046575286,
            54.75591649025257,
            112.72925289048806,
            400.,
        ];
        let words = prepare(camera(), Vec3::Y, 2048, Default::default())?;
        for (i, end) in expected.into_iter().enumerate() {
            assert!((split(0.1, 400., i as u32 + 1, 4) - end).abs() < 1e-10);
            assert!((f32::from_bits(words[20 + 18 * i]) - end as f32).abs() < 1e-5);
            let corner = matrix(&words, i) * Vec4::new(end as f32, end as f32, end as f32, 1.);
            assert!(corner.cmpge(Vec4::ZERO).all() && corner.cmple(Vec4::ONE).all());
        }
        let r = expected[0] * 1.5;
        let bias = r / (2048. * (r + 40.));
        assert!((f64::from(f32::from_bits(words[21])) - bias).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn distant_camera_motion_preserves_the_world_texel_grid() -> Result<(), RenderError> {
        let mut view = camera();
        view.eye.position.0.z = 150_000.;
        let words = prepare(view, Vec3::Y, 1024, Default::default())?;
        view.eye.position.0.x += 0.001;
        let moved = prepare(view, Vec3::Y, 1024, Default::default())?;
        for i in 0..4 {
            let world = Vec4::new(0., 1., 12., 1.);
            let old = matrix(&words, i) * world;
            let new = matrix(&moved, i) * (world - Vec4::X * 0.001);
            assert!(old.abs_diff_eq(new, 1e-6));
        }
        Ok(())
    }

    #[test]
    fn finite_far_clip_and_invalid_input() -> Result<(), RenderError> {
        let mut view = camera();
        view.projection = Mat4::from_cols(Vec4::X, Vec4::Y, Vec4::NEG_Z / 25., Vec4::W + Vec4::Z);
        let words = prepare(view, Vec3::NEG_Y, 128, Default::default())?;
        assert!((f32::from_bits(words[74]) - 25.).abs() < 1e-5);
        view.projection.w_axis.x = -100.;
        let offset = prepare(view, Vec3::NEG_Y, 128, Default::default())?;
        let relative = Vec4::new(100., 0., 2., 1.);
        let uv = matrix(&offset, 0) * relative;
        assert!((uv.y - 0.5).abs() < 1. / 128.);
        assert!(prepare(view, Vec3::ZERO, 128, Default::default()).is_err());
        assert!(prepare(view, Vec3::Y, 0, Default::default()).is_err());
        Ok(())
    }
}
