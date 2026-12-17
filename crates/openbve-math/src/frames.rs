//! OpenBVE world coordinates and left-handed, camera-relative transforms.
//!
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector3.cs`
//!   defines Rotate, Cross and the signed axis constants.
//! - `reference/OpenBVE-master/source/OpenBveApi/World/Orientation3.cs`
//!   stores the side, up and direction axes as X, Y and Z.
//! - `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.TrackElement.cs`
//!   and `reference/OpenBVE-master/source/OpenBveApi/World/Transformations.cs`
//!   use +Y as track up. The yaw, pitch and roll sequence also appears in
//!   `reference/OpenBVE-master/source/OpenBVE/Game/World.cs`.
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector2.cs`
//!   rotates the (X,Z) plane with the opposite sign to yaw around +Y.
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Quaternion.cs`
//!   defines FromAxisAngle separately from its XYZ Euler constructor. The
//!   latter uses a different order from track and camera rotations.
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Matrix4.cs` (Matrix4D)
//!   and `reference/OpenBVE-master/source/LibRender2/BaseRenderer.cs` use
//!   row vectors and reflected OpenGL Z. Here glam multiplies column vectors
//!   and +Z remains forward all the way to the projection.
//!
//! Adapted from Studio's `crates/bve-core/src/track.rs` (basis and roll)
//! and `crates/bve-editor/src/camera.rs` and `renderer.rs` (orthonormal
//! basis and high precision camera subtraction).

use glam::{DMat3, DMat4, DVec3, Mat4, Vec3};

/// Linear distance along the route in metres.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct TrackDistance(pub f64);

/// Zero-based index into a block sequence.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlockIndex(pub usize);

impl TrackDistance {
    /// Index into 1 km streaming partitions, independent of the CSV block
    /// interval. Distances before the route origin have no unsigned index.
    pub fn kilometre_block(self) -> Option<BlockIndex> {
        let km = self.0 / 1000.;
        (self.0 >= 0. && km < usize::MAX as f64).then(|| BlockIndex(km.floor() as usize))
    }
}

/// Distance between running rails in metres.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct RailGauge(pub f64);

/// Signed angle in radians.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Radians64(pub f64);

/// Absolute position in metres (+X right, +Y up, +Z forward).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorldPos64(pub DVec3);

/// GPU-space displacement in metres from the current floating origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraRelativePos(pub Vec3);

/// OpenBVE Vector3.Rotate in Rodrigues form. The caller supplies a unit axis.
/// Positive angles about +Y rotate +Z toward +X.
pub fn rotate(vector: DVec3, unit_axis: DVec3, angle: Radians64) -> DVec3 {
    let (sin, cos) = angle.0.sin_cos();
    vector * cos + unit_axis.cross(vector) * sin + unit_axis * (unit_axis.dot(vector) * (1. - cos))
}

/// A column basis mapping local (side, up, forward) to world axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orientation64 {
    pub direction: DVec3,
    pub up: DVec3,
    pub side: DVec3,
}

impl Orientation64 {
    /// TrackElement and Transformation start with Vector3.Down (+Y) for up.
    pub const IDENTITY: Self = Self {
        direction: DVec3::Z,
        up: DVec3::Y,
        side: DVec3::X,
    };

    /// Orientation3.Default specifically uses Vector3.Up (-Y). This
    /// reflection is only for consumers of that legacy constant.
    pub const ORIENTATION3_DEFAULT: Self = Self {
        up: DVec3::NEG_Y,
        ..Self::IDENTITY
    };

    /// Orthonormalize a look direction and up hint. Reject degenerate frames
    /// instead of propagating a NaN or choosing an arbitrary roll.
    pub fn from_direction_up(direction: DVec3, up_hint: DVec3) -> Option<Self> {
        let direction = direction.try_normalize()?;
        let side = up_hint.try_normalize()?.cross(direction);
        // Studio's basis_from_forward_up rejects nearly parallel axes
        // when the length of their unit-vector cross product is <= 1e-8.
        if side.length_squared() <= 1e-16 {
            return None;
        }
        let side = side.try_normalize()?;
        let up = direction.cross(side).try_normalize()?;
        Some(Self {
            direction,
            up,
            side,
        })
    }

    /// Apply yaw about up, negative pitch about the yawed side, then
    /// negative roll about the resulting direction. Positive pitch climbs
    /// and positive roll lowers the right-hand rail.
    pub fn from_yaw_pitch_roll(yaw: Radians64, pitch: Radians64, roll: Radians64) -> Self {
        let (sy, cy) = yaw.0.sin_cos();
        let (sp, cp) = pitch.0.sin_cos();
        let (sr, cr) = roll.0.sin_cos();
        let direction = DVec3::new(sy * cp, sp, cy * cp);
        let side = DVec3::new(cy, 0., -sy);
        let up = direction.cross(side);
        Self {
            direction,
            up: up * cr + side * sr,
            side: side * cr - up * sr,
        }
    }

    fn basis(self) -> DMat3 {
        DMat3::from_cols(self.side, self.up, self.direction)
    }

    /// Vector3.Rotate(Orientation3) without any translation.
    pub fn transform_vector(self, local: DVec3) -> DVec3 {
        self.basis() * local
    }
}

/// Immutable anchor shared by model, view and culling computations in a frame.
/// Set it to the eye for a rotation-only view, or to a nearby snapped origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatingOrigin {
    pub anchor: WorldPos64,
}

impl FloatingOrigin {
    pub const fn new(anchor: WorldPos64) -> Self {
        Self { anchor }
    }

    /// Subtract at world precision before converting to a GPU vector.
    pub fn relative(self, world: WorldPos64) -> CameraRelativePos {
        CameraRelativePos((world.0 - self.anchor.0).as_vec3())
    }

    /// Rigid transform from local metres into the current frame.
    pub fn model_matrix(self, world: WorldPos64, orientation: Orientation64) -> Mat4 {
        Mat4::from_mat3_translation(orientation.basis().as_mat3(), self.relative(world).0)
    }

    /// Transform frame-relative positions into a +Z forward eye space.
    /// For orthonormal camera axes, the inverse rotation is the transpose.
    pub fn view_matrix(self, eye: WorldPos64, orientation: Orientation64) -> Mat4 {
        let inverse = orientation.basis().transpose();
        let translation = inverse * (self.anchor.0 - eye.0);
        DMat4::from_mat3_translation(inverse, translation).as_mat4()
    }
}
