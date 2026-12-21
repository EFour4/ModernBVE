//! World coordinates, track geometry, camera-relative rendering and culling.
//!
//! Reference conventions and Studio adaptations are documented in each module.
//! The legacy CSV/RW track builder and standalone spline evaluators are distinct.

#![forbid(unsafe_code)]

pub mod bounds;
pub mod cant;
pub mod frames;
pub mod projection;
pub mod solar;
pub mod spline;
pub mod track;

pub use bounds::*;
pub use cant::*;
pub use frames::*;
pub use projection::*;
pub use solar::*;
pub use spline::*;
pub use track::*;
