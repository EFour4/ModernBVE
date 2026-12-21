//! Scene preparation, visibility, and lighting above the graphics interface.
//!
//! Reference renderer entry point is `reference/OpenBVE-master/source/LibRender2/BaseRenderer.cs`.

#![forbid(unsafe_code)]

mod frame;
mod material;
pub use material::{
    Finish, ImageId, MaterialState, ParkedMaterials, PreparedTextures, Residency, TextureUpload,
    default_texture_budget,
};
pub mod geometry;
pub mod lighting;
pub mod switch_map;
pub mod texture;
pub mod ui;
pub mod visibility;
pub use frame::*;
