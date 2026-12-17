//! Animated asset declarations in native +Z forward coordinates, adapted from
//! Studio bve-formats/src/animated.rs. References remain authored strings so
//! parsing does not require mounting a complete route. Use [load_animated]
//! to expand includes and load static states from disk.
//!
//! - `reference/OpenBVE-master/source/Plugins/Object.Animated/Plugin.Parser.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.Animated/Enums/AnimatedKey.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.Animated/Enums/AnimatedSection.cs`
//! - `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/CFG/ConfigFile.cs`
//! - `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/Block.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Objects/ObjectTypes/AnimatedObject/AnimatedWorldObject.StateSound.cs`

use crate::{
    DiagnosticWarning, FormatError, FunctionScriptProgram,
    encoding::{TextEncoding, read_text},
    script::Damping,
};
use glam::{DVec2, DVec3};
use std::path::{Path, PathBuf};
mod loader;
mod parser;
mod playback;
pub use loader::{AnimatedCollection, LoadedObject, LoadedSound, load_animated};
pub use parser::parse_animated;
pub use playback::{AnimationFrame, AnimationInstance, AxlePositions, SoundFrame, SoundInstance};

pub fn read_animated(
    path: &Path,
    encoding: Option<TextEncoding>,
) -> Result<AnimatedDocument, FormatError> {
    let text = read_text(path, encoding)?;
    parse_animated(&text.text, path)
}

#[derive(Debug, Clone)]
pub struct AnimatedDocument {
    pub path: PathBuf,
    pub sections: Vec<AnimatedSection>,
    /// One-based header line for each parsed section.
    pub section_lines: Vec<usize>,
    pub warnings: Vec<DiagnosticWarning>,
}

#[derive(Debug, Clone)]
pub enum AnimatedSection {
    Include(IncludeBlock),
    Object(Box<ObjectBlock>),
    Sound(Box<SoundBlock>),
    StateChangeSound(Box<SoundBlock>),
}
#[derive(Debug, Clone)]
pub struct IncludeBlock {
    pub position: DVec3,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureOverride {
    #[default]
    None,
    Timetable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectBlock {
    pub position: DVec3,
    /// Null or blank slots are transparent states. Never compact the list.
    pub states: Vec<Option<String>>,
    pub state_function: Option<FunctionScriptProgram>,
    pub translation_axes: [DVec3; 3],
    pub translation: [Option<FunctionScriptProgram>; 3],
    pub rotation_axes: [DVec3; 3],
    pub rotation: [Option<FunctionScriptProgram>; 3],
    /// Extension for cab controls, following the rotation damping convention.
    pub translation_damping: [Option<Damping>; 3],
    pub damping: [Option<Damping>; 3],
    pub scale: [Option<FunctionScriptProgram>; 3],
    pub texture_axes: [DVec2; 2],
    pub texture_shift: [Option<FunctionScriptProgram>; 2],
    pub track_follower: Option<FunctionScriptProgram>,
    pub axles: DVec2,
    pub texture_override: TextureOverride,
    pub refresh_rate: f64,
    /// External .cs scripts are retained for host handling. They are never
    /// loaded or executed as native code by this crate.
    pub external_scripts: Vec<(String, String)>,
}
impl ObjectBlock {
    fn new(position: DVec3, states: Vec<Option<String>>) -> Self {
        Self {
            position,
            states,
            state_function: None,
            translation_axes: [DVec3::X, DVec3::Y, DVec3::Z],
            translation: Default::default(),
            rotation_axes: [DVec3::X, DVec3::Y, DVec3::Z],
            rotation: Default::default(),
            translation_damping: [None; 3],
            damping: [None; 3],
            scale: Default::default(),
            texture_axes: [DVec2::X, DVec2::Y],
            texture_shift: Default::default(),
            track_follower: None,
            axles: DVec2::new(1., -1.),
            texture_override: TextureOverride::None,
            refresh_rate: 0.,
            external_scripts: Vec::new(),
        }
    }

    pub fn texture_repeat(&self) -> [bool; 2] {
        std::array::from_fn(|i| {
            self.texture_shift
                .iter()
                .zip(self.texture_axes)
                .any(|(f, v)| f.is_some() && v[i] != 0.)
        })
    }
}

#[derive(Debug, Clone)]
pub struct SoundBlock {
    pub position: DVec3,
    pub files: Vec<Option<String>>,
    pub single_buffer: bool,
    pub radius: f64,
    pub pitch: f64,
    pub volume: f64,
    pub pitch_function: Option<FunctionScriptProgram>,
    pub volume_function: Option<FunctionScriptProgram>,
    pub track_follower: Option<FunctionScriptProgram>,
    /// Previous object or include section consumed by StateChangeSound.
    pub object_section: Option<usize>,
    pub play_on_show: Option<bool>,
    pub play_on_hide: Option<bool>,
}
impl SoundBlock {
    pub fn file_for_transition(&self, old: i32, new: i32) -> Option<&str> {
        if old == new || self.object_section.is_none() {
            return None;
        }
        // Block.TryGetValue(ref bool) writes only truthy input. Both
        // playback defaults are true, even when an authored flag is false.
        // Preserve the authored option above for diagnostics and editors.
        let index = if self.single_buffer {
            0
        } else {
            usize::try_from(new).ok()?
        };
        self.files.get(index)?.as_deref()
    }
}
