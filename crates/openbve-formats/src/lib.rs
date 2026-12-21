//! Renderer-independent OpenBVE asset loading.
//!
//! Use [encoding] for source locations, [vfs] for BVE path rules, [texture]
//! for decoded pixels, [mesh] for static objects and [animated] for scripted
//! assemblies. [script] evaluates compiled programs against a simulator host.
//! [route] resolves CSV/RW commands into track geometry and events. [train]
//! loads rolling stock and [cab] binds panel instruments, sounds and ATS files.

#![forbid(unsafe_code)]

pub mod animated;
pub mod cab;
pub mod common;
pub mod derived_cache;
pub mod encoding;
pub mod interface;
pub mod mesh;
mod numeric;
pub mod route;
pub mod script;
pub mod texture;
pub mod train;
pub mod vfs;

pub use common::*;
