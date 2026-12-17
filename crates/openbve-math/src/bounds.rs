//! World-space picking and camera-relative culling bounds.
//!
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/Mesh.cs` reserves two
//! corners for a mesh bounding box but provides no slab intersection. Adapted
//! from openBVE 3D Route & Asset Studio's `crates/bve-editor/src/geom.rs`
//! and `crates/bve-editor/src/bvh.rs` (MIT, 2026 Studio contributors).

use crate::{FloatingOrigin, WorldPos64};
use glam::{DVec3, Vec3A};

/// A world-space ray parameterized by distance in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray64 {
    origin: WorldPos64,
    direction: DVec3,
}

impl Ray64 {
    pub fn new(origin: WorldPos64, direction: DVec3) -> Option<Self> {
        if !origin.0.is_finite() {
            return None;
        }
        Some(Self {
            origin,
            direction: direction.try_normalize()?,
        })
    }

    pub fn point_at(self, distance: f64) -> WorldPos64 {
        WorldPos64(self.origin.0 + self.direction * distance)
    }
}

/// World-space box with inclusive faces. Zero-volume boxes are valid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb64 {
    pub min: WorldPos64,
    pub max: WorldPos64,
}

impl Aabb64 {
    pub fn from_corners(a: WorldPos64, b: WorldPos64) -> Self {
        Self {
            min: WorldPos64(a.0.min(b.0)),
            max: WorldPos64(a.0.max(b.0)),
        }
    }

    pub fn center(self) -> WorldPos64 {
        WorldPos64(self.min.0 * 0.5 + self.max.0 * 0.5)
    }

    pub fn half_extents(self) -> DVec3 {
        self.max.0 * 0.5 - self.min.0 * 0.5
    }

    /// Rebase both corners at full precision before rounding to GPU coordinates.
    pub fn relative(self, origin: FloatingOrigin) -> Aabb32 {
        Aabb32 {
            min: origin.relative(self.min).0.into(),
            max: origin.relative(self.max).0.into(),
        }
    }

    /// First hit in the closed forward interval `[near, far]` in metres.
    /// Parallel rays on a face and rays starting inside are hits.
    pub fn intersects_ray(self, ray: Ray64, mut near: f64, mut far: f64) -> Option<f64> {
        let (min, max) = (self.min.0, self.max.0);
        if !min.is_finite()
            || !max.is_finite()
            || !min.cmple(max).all()
            || !near.is_finite()
            || near < 0.
            || far.is_nan()
            || far < near
        {
            return None;
        }
        for axis in 0..3 {
            let start = ray.origin.0[axis];
            let direction = ray.direction[axis];
            // Exact zero handles both signs of zero. Tiny nonzero components
            // can still reach a distant slab, so avoid an epsilon cutoff.
            if direction == 0. {
                if start < min[axis] || start > max[axis] {
                    return None;
                }
                continue;
            }
            let a = (min[axis] - start) / direction;
            let b = (max[axis] - start) / direction;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return None;
            }
        }
        near.is_finite().then_some(near)
    }
}

/// Camera-relative coordinates, aligned for SIMD plane tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb32 {
    pub min: Vec3A,
    pub max: Vec3A,
}

impl Aabb32 {
    pub fn from_center_half(center: Vec3A, half: Vec3A) -> Self {
        let half = half.abs();
        Self {
            min: center - half,
            max: center + half,
        }
    }

    pub fn center(self) -> Vec3A {
        self.min * 0.5 + self.max * 0.5
    }

    pub fn half_extents(self) -> Vec3A {
        self.max * 0.5 - self.min * 0.5
    }
}

/// Camera-relative sphere with radius in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundingSphere {
    pub center: Vec3A,
    pub radius: f32,
}
