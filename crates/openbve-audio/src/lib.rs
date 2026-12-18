//! Spatial sound playback and acoustic effects.
//!
//! Feed car state at simulation cadence and render stereo blocks at device cadence.
//! The mixer does not require a sound device or a wall clock.

#![forbid(unsafe_code)]

mod car;
mod decode;
mod flac;
mod mixer;
mod stream;
pub use stream::OutputStream;

pub use car::*;
pub use decode::Clip;
pub use mixer::*;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("audio input failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("Vorbis decoder: {0}")]
    Vorbis(#[from] symphonia::core::errors::Error),
    #[error("invalid or unsupported sound data")]
    Invalid,
    #[error("invalid tunnel parameters")]
    Tunnel,
}
