//! Graphics device, resource lifetime, and frame graph interfaces.
//!
//! Native graphics calls and their safety invariants belong inside this crate.

mod api;
#[cfg(windows)]
pub mod desktop;
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "desktop_sdl.rs"]
pub mod desktop;
#[cfg(windows)]
pub mod dx11;
#[cfg(windows)]
pub mod dx12;
#[cfg(windows)]
mod dxgi;
pub mod graph;
#[cfg(test)]
mod ray_tests;
pub mod shader;
mod validate;
pub mod vulkan;

pub use api::*;
pub use graph::RenderGraph;
