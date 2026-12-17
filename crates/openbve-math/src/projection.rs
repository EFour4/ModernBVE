//! Left-handed +Z-forward projection and Gribb–Hartmann frustum extraction.
//!
//! Reference camera conventions were checked in
//! `reference/OpenBVE-master/source/OpenBveApi/Math/Matrix4.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector4.cs` and
//! `reference/OpenBVE-master/source/LibRender2/Shadows/FrustumUtils.cs`.
//! The new GPU contract replaces the reference's row-vector convention and
//! `[-1, 1]` depth with column vectors and `0 <= clip.z <= clip.w`.
//! Y remains up for all backends. Vulkan can flip Y with a negative viewport
//! height. The Studio camera's RH reflection is unnecessary here.

use crate::{Aabb32, BoundingSphere, Radians64};
use glam::{DMat4, Mat4, Vec3A, Vec4, dcamera::lh::proj::directx};
use thiserror::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DepthMode {
    /// Clear to zero and compare greater. Near maps to one.
    #[default]
    ReverseZ,
    /// Clear to one and compare less. Near maps to zero.
    StandardZ,
}

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ProjectionError {
    #[error("expected a finite vertical field of view in (0, pi) and a positive finite aspect")]
    InvalidLens,
    #[error("expected finite, ordered horizontal and vertical bounds")]
    InvalidBounds,
    #[error("expected finite near < far and a positive near distance for perspective")]
    InvalidDepth,
    #[error("the view-projection matrix does not define six finite clip planes")]
    DegenerateFrustum,
}

impl DepthMode {
    fn endpoints(self, near: f64, far: f64) -> Result<(f64, f64), ProjectionError> {
        if !near.is_finite() || !far.is_finite() || near >= far {
            return Err(ProjectionError::InvalidDepth);
        }
        Ok(match self {
            Self::ReverseZ => (far, near),
            Self::StandardZ => (near, far),
        })
    }
}

fn gpu_matrix(projection: DMat4) -> Result<Mat4, ProjectionError> {
    let matrix = projection.as_mat4();
    // In Standard-Z an extreme far/near ratio can round the Z scale
    // to exactly one, silently removing the perspective far plane.
    if !matrix.is_finite()
        || matrix.x_axis.x == 0.
        || matrix.y_axis.y == 0.
        || matrix.z_axis.z == 0.
        || matrix.z_axis.z == matrix.z_axis.w
        || (matrix.z_axis.w != 0. && matrix.w_axis.z == 0.)
    {
        return Err(ProjectionError::DegenerateFrustum);
    }
    Ok(matrix)
}

/// A finite, symmetric perspective lens. Pass physical near and far distances
/// in increasing order for both depth modes.
pub fn perspective_lh(
    vertical_fov: Radians64,
    aspect: f64,
    near: f64,
    far: f64,
    depth: DepthMode,
) -> Result<Mat4, ProjectionError> {
    if !(vertical_fov.0 > 0. && vertical_fov.0 < std::f64::consts::PI)
        || !aspect.is_finite()
        || aspect <= 0.
    {
        return Err(ProjectionError::InvalidLens);
    }
    if near <= 0. {
        return Err(ProjectionError::InvalidDepth);
    }
    let (a, b) = depth.endpoints(near, far)?;
    gpu_matrix(directx::perspective(vertical_fov.0, aspect, a, b))
}

/// Off-center orthographic projection. The near plane may lie behind the eye.
pub fn orthographic_lh(
    left: f64,
    right: f64,
    bottom: f64,
    top: f64,
    near: f64,
    far: f64,
    depth: DepthMode,
) -> Result<Mat4, ProjectionError> {
    if ![left, right, bottom, top].into_iter().all(f64::is_finite) || left >= right || bottom >= top
    {
        return Err(ProjectionError::InvalidBounds);
    }
    let (a, b) = depth.endpoints(near, far)?;
    gpu_matrix(directx::orthographic(left, right, bottom, top, a, b))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Classification {
    Outside,
    /// Touching or crossing a plane. Conservative near edges and corners.
    Intersecting,
    Inside,
}

#[derive(Clone, Copy, Debug)]
struct Plane {
    normal: Vec3A,
    offset: f32,
}

impl Plane {
    fn new(coefficients: Vec4) -> Result<Self, ProjectionError> {
        let normal = coefficients.truncate();
        let length = normal.as_dvec3().length();
        if length == 0. {
            return Err(ProjectionError::DegenerateFrustum);
        }
        let unit = (coefficients.as_dvec4() / length).as_vec4();
        if !unit.is_finite() {
            return Err(ProjectionError::DegenerateFrustum);
        }
        Ok(Self {
            normal: unit.truncate().into(),
            offset: unit.w,
        })
    }
}

/// Six inward-facing normalized planes in camera-relative space.
#[derive(Clone, Copy, Debug)]
pub struct Frustum {
    planes: [Plane; 6],
}

impl Frustum {
    /// Extract from `projection * view`. The two depth inequalities hold
    /// identically in both modes, swapping physical near and far roles.
    pub fn from_view_projection(matrix: Mat4) -> Result<Self, ProjectionError> {
        let (x, y, z, w) = (matrix.row(0), matrix.row(1), matrix.row(2), matrix.row(3));
        Ok(Self {
            planes: [
                Plane::new(w + x)?,
                Plane::new(w - x)?,
                Plane::new(w + y)?,
                Plane::new(w - y)?,
                Plane::new(z)?,
                Plane::new(w - z)?,
            ],
        })
    }

    pub fn contains_point(&self, point: Vec3A) -> bool {
        self.planes
            .iter()
            .all(|p| p.normal.dot(point) + p.offset >= 0.)
    }

    pub fn classify_aabb(&self, bounds: Aabb32) -> Classification {
        if !bounds.min.is_finite() || !bounds.max.is_finite() || !bounds.min.cmple(bounds.max).all()
        {
            return Classification::Outside;
        }
        let half = bounds.half_extents();
        self.classify(bounds.center(), |normal| normal.abs().dot(half))
    }

    pub fn classify_sphere(&self, sphere: BoundingSphere) -> Classification {
        if !sphere.center.is_finite() || !sphere.radius.is_finite() || sphere.radius < 0. {
            return Classification::Outside;
        }
        self.classify(sphere.center, |_| sphere.radius)
    }

    fn classify(&self, center: Vec3A, projected_radius: impl Fn(Vec3A) -> f32) -> Classification {
        let mut result = Classification::Inside;
        for plane in &self.planes {
            let distance = plane.normal.dot(center) + plane.offset;
            let radius = projected_radius(plane.normal);
            if distance < -radius {
                return Classification::Outside;
            }
            if distance <= radius {
                result = Classification::Intersecting;
            }
        }
        result
    }
}
