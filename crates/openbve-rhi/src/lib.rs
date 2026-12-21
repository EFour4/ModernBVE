//! Graphics device, resource lifetime, and frame graph interfaces.
//!
//! Native graphics calls and their safety invariants belong inside this crate.

mod api;
pub mod cache;
#[cfg(windows)]
pub mod faults;
pub mod hardware;
pub use hardware::{HardwareCapabilities, RebarMode, RebarStats, RebarUploadMode};
pub mod memory;
pub use memory::MemoryReport;
pub mod pso;
/// One material array at t1, then t6..t20 above the four sampler slots.
pub const MATERIAL_REGISTERS: [u32; 16] =
    [1, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];
pub mod profile;
mod temporal;
pub use temporal::*;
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
#[cfg(test)]
mod settings_tests;
pub mod shader;
mod validate;
pub mod vulkan;

pub use api::*;
pub use graph::RenderGraph;
