//! Renderer-independent asset types adapted from Studio's bve-formats/src/mesh.rs.
//! Reference fields and flags come from `reference/OpenBVE-master/source/OpenBveApi/Objects/MeshMaterial.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/MeshMaterial.Flags.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/Helpers/Material.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Textures/Textures.TransparencyType.cs` and
//! `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/FunctionScript.cs`.

use glam::{DVec2, DVec3};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FormatError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}:{line}:{column}: {message}")]
    Parse {
        path: PathBuf,
        line: usize,
        column: usize,
        message: String,
    },
    #[error("{path}:{line}:{column}: invalid {encoding} at byte {offset}")]
    Encoding {
        path: PathBuf,
        line: usize,
        column: usize,
        offset: usize,
        encoding: &'static str,
    },
    #[error("invalid asset path {path}: {message}")]
    Path { path: PathBuf, message: String },
    #[error("invalid asset: {0}")]
    Invalid(String),
    #[error("unsupported asset feature: {0}")]
    Unsupported(String),
}

impl FormatError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
    pub fn parse(
        path: impl Into<PathBuf>,
        line: usize,
        column: usize,
        message: impl Into<String>,
    ) -> Self {
        Self::Parse {
            path: path.into(),
            line,
            column,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticWarning {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedAssetPath(pub PathBuf);
impl AsRef<Path> for ResolvedAssetPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransparencyClass {
    Opaque,
    PartialCutout,
    SmoothAlpha,
}

/// Tightly packed, top-left first. The class includes all-transparent images in PartialCutout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawImageRgba8 {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub transparency: TransparencyClass,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct MeshVertex {
    pub position: DVec3,
    pub normal: DVec3,
    pub uv: DVec2,
    pub light_uv: Option<DVec2>,
    pub color: Option<[f32; 4]>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    #[default]
    Normal,
    Additive,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GlowAttenuation {
    #[default]
    None,
    DivideExponent2,
    DivideExponent4,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub color: [u8; 4],
    pub emissive: [u8; 4],
    pub specular: [u8; 3],
    pub transparent_color: Option<[u8; 3]>,
    pub daytime: Option<String>,
    pub nighttime: Option<String>,
    pub lightmap: Option<String>,
    pub transparency_texture: Option<String>,
    pub blend: BlendMode,
    pub glow_half_distance: u16,
    pub glow_attenuation: GlowAttenuation,
    pub disable_lighting: bool,
    pub cross_fade: bool,
    pub disable_texture_alpha: bool,
    pub no_shadow: bool,
    pub transparent_bmp_only: bool,
    pub emissive_enabled: bool,
    pub specular_enabled: bool,
    pub wrap: Option<[bool; 2]>,
    /// Additional authored material properties such as text overlays.
    pub properties: Vec<(String, String)>,
}
impl Default for Material {
    fn default() -> Self {
        Self {
            color: [255; 4],
            emissive: [0, 0, 0, 255],
            specular: [0; 3],
            transparent_color: None,
            daytime: None,
            nighttime: None,
            lightmap: None,
            transparency_texture: None,
            blend: BlendMode::Normal,
            glow_half_distance: 0,
            glow_attenuation: GlowAttenuation::None,
            disable_lighting: false,
            cross_fade: false,
            disable_texture_alpha: false,
            no_shadow: false,
            transparent_bmp_only: false,
            emissive_enabled: false,
            specular_enabled: false,
            wrap: None,
            properties: Vec::new(),
        }
    }
}

/// Triangle index offsets in the shared index buffer, measured in indices.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MaterialBatch {
    pub first_index: u32,
    pub index_count: u32,
    pub double_sided: bool,
    pub material: Material,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct StaticMesh32 {
    pub vertices: Vec<MeshVertex>,
    pub indices: Vec<u32>,
    pub batches: Vec<MaterialBatch>,
    /// LokSim group members can drive visibility or billboarding independently.
    pub controllers: Vec<BatchController>,
    pub warnings: Vec<DiagnosticWarning>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BatchController {
    pub batches: std::ops::Range<usize>,
    pub action: BatchAction,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BatchAction {
    State(FunctionScriptProgram),
    Rotate {
        axis: DVec3,
        program: FunctionScriptProgram,
    },
}

/// Compiled code is independent of the per-instance previous result.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionScriptProgram {
    pub(crate) instructions: Vec<crate::script::Instruction>,
    pub(crate) max_stack: usize,
}
