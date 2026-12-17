//! Classic OpenBVE interface assets. No platform or display dependencies.
use crate::FormatError;
use std::{fs, path::Path};
type Result<T> = std::result::Result<T, FormatError>;

mod controls;
mod hud;
mod illustrations;
mod language;
mod options;
#[cfg(test)]
mod tests;

pub use controls::{Binding, ControlInput, Controls};
pub use hud::{HudElement, parse_hud, read_hud};
pub use illustrations::{Illustrations, StationLabel};
pub use language::Language;
pub use options::{GraphicsOptions, Options};

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| FormatError::io(path, e))
}
fn invalid(message: impl Into<String>) -> FormatError {
    FormatError::Invalid(message.into())
}
fn content(line: &str) -> &str {
    let line = line.trim_start_matches('\u{feff}');
    line.split_once(';').map_or(line, |p| p.0).trim()
}
