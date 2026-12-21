//! One validated WGSL entry point, translated for all three backends.
//! The portable binding convention is group zero, with the WGSL binding
//! number used unchanged for the SPIR-V binding and HLSL register index.

mod dxc;
pub mod precompiled;
pub use precompiled::{
    BakeSummary, ShaderKind, StaticShaderSpec, active_manifest_digest, bake_all, static_shaders,
    stats_snapshot, verify_bundle,
};
pub(crate) const FULLSCREEN: &str = "
@vertex fn fullscreen(@builtin(vertex_index) v:u32) -> @builtin(position) vec4f {
    return vec4f(select(-1.,3.,v==1u),select(-1.,3.,v==2u),0.,1.);
}";

#[cfg(test)]
pub(crate) const TEST_BLIT: &str = "
@group(0) @binding(0) var<storage,read> frame:array<u32>;
@fragment fn blit(@builtin(position) p:vec4f) -> @location(0) vec4f {
    return unpack4x8unorm(frame[u32(p.y)*3u + u32(p.x)]);
}";
#[cfg(windows)]
mod fxc;
#[cfg(windows)]
pub(crate) use fxc::compile_sm5;
#[cfg(test)]
mod tests;

pub use dxc::find_dxc;
mod ray;
use naga::back::{hlsl, pipeline_constants, spv};
use naga::valid::{Capabilities, ModuleInfo, ValidationFlags, Validator};
#[cfg(windows)]
pub(crate) use ray::ray_dxil;
pub(crate) use ray::ray_spirv;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Stage {
    Vertex,
    Fragment,
    Compute,
}

impl From<Stage> for naga::ShaderStage {
    fn from(value: Stage) -> Self {
        match value {
            Stage::Vertex => Self::Vertex,
            Stage::Fragment => Self::Fragment,
            Stage::Compute => Self::Compute,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hlsl {
    pub source: String,
    /// The emitted symbol may differ from the WGSL name for HLSL keywords.
    pub entry: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Translation {
    pub spirv: Vec<u32>,
    pub sm5: Hlsl,
    pub sm6: Hlsl,
    /// Group-zero registers actually referenced by the selected entry point.
    pub bindings: Vec<(u32, naga::AddressSpace)>,
    pub(crate) workgroup_size: [u32; 3],
    stage: Stage,
}

#[derive(Debug, thiserror::Error)]
pub enum ShaderError {
    #[error("WGSL parse error\n{0}")]
    Parse(String),
    #[error("WGSL validation error\n{0}")]
    Validation(String),
    #[error("missing {0:?} entry point '{1}'")]
    Entry(Stage, String),
    #[error("WGSL specialization failed: {0}")]
    Specialization(String),
    #[error("unsupported portable shader binding {0:?}")]
    Binding(naga::ResourceBinding),
    #[error("SPIR-V generation failed: {0}")]
    Spirv(#[from] spv::Error),
    #[error("HLSL generation failed: {0}")]
    Hlsl(#[from] hlsl::Error),
    #[error("HLSL entry point binding failed: {0}")]
    Reflection(#[from] hlsl::EntryPointError),
    #[error("unrecognized Naga sampler declaration")]
    Sampler,
    #[error("DXC I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("DXC failed: {0}")]
    Dxc(String),
}

/// Translate a single stage, applying the WGSL defaults for pipeline constants.
/// Unspecified required overrides are errors. No native compiler or GPU is required.
pub fn translate(source: &str, stage: Stage, entry: &str) -> Result<Translation, ShaderError> {
    translate_stage(source, stage, entry, None, false)
}

#[cfg(windows)]
pub(crate) fn translate_dx12_vertex(input: crate::Shader<'_>) -> crate::Result<Translation> {
    // SV_VertexID and SV_InstanceID omit the indirect record's base
    // offsets. ExecuteIndirect supplies these to Naga as root constants.
    let translated = translate_stage(
        input.wgsl,
        Stage::Vertex,
        input.entry,
        Some(hlsl::BindTarget::default()),
        false,
    )?;
    crate::validate::layout(translated, Stage::Vertex)
}

type TranslationCache = std::sync::Mutex<std::collections::HashMap<(String, String), Translation>>;

pub(crate) fn translate_sampled(input: crate::Shader<'_>) -> Result<Translation, ShaderError> {
    static CACHE: std::sync::OnceLock<TranslationCache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (input.entry.to_owned(), input.wgsl.to_owned());
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(hit);
    }
    let translated = translate_stage(input.wgsl, Stage::Compute, input.entry, None, true)?;
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, translated.clone());
    Ok(translated)
}

pub(crate) fn resolve_spirv(
    kind: ShaderKind,
    stage: Stage,
    input: crate::Shader<'_>,
) -> crate::Result<(Vec<u32>, [u32; 3])> {
    if let Some(hit) = precompiled::lookup(
        precompiled::TargetFormat::Spirv,
        kind,
        stage,
        input.entry,
        input.wgsl,
    ) && let Some((words, wg, bindings)) = hit.into_spirv_words()
    {
        let valid = match kind {
            ShaderKind::Presentation => crate::validate::presentation_bindings_valid(&bindings),
            ShaderKind::Standard | ShaderKind::Dx12Vertex => {
                crate::validate::layout_bindings_valid(&bindings, stage)
            }
            ShaderKind::Sampled | ShaderKind::Ray => true,
        };
        if valid {
            return Ok((words, wg));
        }
    }
    let translated = match kind {
        ShaderKind::Presentation => crate::validate::presentation(input)?,
        ShaderKind::Standard => crate::validate::shader(input, stage)?,
        ShaderKind::Sampled => translate_sampled(input)?,
        ShaderKind::Dx12Vertex => translate(input.wgsl, stage, input.entry)?,
        ShaderKind::Ray => {
            return Ok((ray::ray_spirv()?, [8, 8, 1]));
        }
    };
    precompiled::record_source_compile();
    let mut bytes = Vec::with_capacity(translated.spirv.len() * 4);
    for w in &translated.spirv {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    precompiled::store_disk(
        precompiled::DiskShaderDesc {
            target: precompiled::TargetFormat::Spirv,
            kind,
            stage,
            entry: input.entry,
            source: input.wgsl,
            workgroup_size: translated.workgroup_size,
            bindings: &translated.bindings,
        },
        &bytes,
    );
    Ok((translated.spirv, translated.workgroup_size))
}

#[cfg(windows)]
pub(crate) fn resolve_dxil(
    kind: ShaderKind,
    stage: Stage,
    input: crate::Shader<'_>,
) -> crate::Result<Vec<u8>> {
    if let Some(hit) = precompiled::lookup(
        precompiled::TargetFormat::Dxil,
        kind,
        stage,
        input.entry,
        input.wgsl,
    ) {
        let valid = match kind {
            ShaderKind::Presentation => crate::validate::presentation_bindings_valid(&hit.bindings),
            ShaderKind::Standard | ShaderKind::Dx12Vertex => {
                crate::validate::layout_bindings_valid(&hit.bindings, stage)
            }
            ShaderKind::Sampled | ShaderKind::Ray => true,
        };
        if valid && dxc::has_dxil_program(&hit.bytes) {
            return Ok(hit.bytes);
        }
    }
    let translated = match kind {
        ShaderKind::Presentation => crate::validate::presentation(input)?,
        ShaderKind::Dx12Vertex => translate_dx12_vertex(input)?,
        ShaderKind::Standard => crate::validate::shader(input, stage)?,
        ShaderKind::Sampled => translate_sampled(input)?,
        ShaderKind::Ray => return ray::ray_dxil(),
    };
    let dxc = find_dxc()
        .ok_or_else(|| crate::RhiError::Compile("DXC not found, set DXC to dxc.exe".into()))?;
    let bytes = translated.compile_dxil(&dxc)?;
    precompiled::record_source_compile();
    precompiled::store_disk(
        precompiled::DiskShaderDesc {
            target: precompiled::TargetFormat::Dxil,
            kind,
            stage,
            entry: input.entry,
            source: input.wgsl,
            workgroup_size: translated.workgroup_size,
            bindings: &translated.bindings,
        },
        &bytes,
    );
    Ok(bytes)
}

#[cfg(windows)]
pub(crate) fn resolve_sm5(
    kind: ShaderKind,
    stage: Stage,
    input: crate::Shader<'_>,
) -> crate::Result<Vec<u8>> {
    if let Some(hit) = precompiled::lookup(
        precompiled::TargetFormat::Sm5,
        kind,
        stage,
        input.entry,
        input.wgsl,
    ) {
        let valid = match kind {
            ShaderKind::Presentation => crate::validate::presentation_bindings_valid(&hit.bindings),
            ShaderKind::Standard | ShaderKind::Dx12Vertex => {
                crate::validate::layout_bindings_valid(&hit.bindings, stage)
            }
            ShaderKind::Sampled | ShaderKind::Ray => true,
        };
        if valid && hit.bytes.starts_with(b"DXBC") {
            return Ok(hit.bytes);
        }
    }
    let translated = match kind {
        ShaderKind::Presentation => crate::validate::presentation(input)?,
        ShaderKind::Standard | ShaderKind::Dx12Vertex => crate::validate::shader(input, stage)?,
        ShaderKind::Sampled => translate_sampled(input)?,
        ShaderKind::Ray => {
            return Err(crate::RhiError::Invalid(
                "SM 5.0 does not support ray queries",
            ));
        }
    };
    let wg = translated.workgroup_size;
    let bindings = translated.bindings.clone();
    let bytes = compile_sm5(translated, stage)?;
    precompiled::record_source_compile();
    precompiled::store_disk(
        precompiled::DiskShaderDesc {
            target: precompiled::TargetFormat::Sm5,
            kind,
            stage,
            entry: input.entry,
            source: input.wgsl,
            workgroup_size: wg,
            bindings: &bindings,
        },
        &bytes,
    );
    Ok(bytes)
}

fn translate_stage(
    source: &str,
    stage: Stage,
    entry: &str,
    special_constants_binding: Option<hlsl::BindTarget>,
    sampled: bool,
) -> Result<Translation, ShaderError> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| ShaderError::Parse(e.emit_to_string(source)))?;
    let info = Validator::new(ValidationFlags::all(), Capabilities::default())
        .validate(&module)
        .map_err(|e| ShaderError::Validation(e.emit_to_string(source)))?;
    if !module
        .entry_points
        .iter()
        .any(|ep| ep.stage == stage.into() && ep.name == entry)
    {
        return Err(ShaderError::Entry(stage, entry.into()));
    }
    let (module, info) = pipeline_constants::process_overrides(
        &module,
        &info,
        Some((stage.into(), entry)),
        &Default::default(),
    )
    .map_err(|e| ShaderError::Specialization(e.to_string()))?;

    let mut spv_options = spv::Options {
        bounds_check_policies: naga::proc::index::BoundsCheckPolicies {
            index: naga::proc::index::BoundsCheckPolicy::ReadZeroSkipWrite,
            // Naga cannot emit a conditional SPIR-V atomic instruction.
            // Clamp indices in atomic kernels, retaining bounds protection.
            buffer: if module
                .types
                .iter()
                .any(|(_, ty)| matches!(ty.inner, naga::TypeInner::Atomic(_)))
            {
                naga::proc::index::BoundsCheckPolicy::Restrict
            } else {
                naga::proc::index::BoundsCheckPolicy::ReadZeroSkipWrite
            },
            ..Default::default()
        },
        // Naga's default adds debug records in debug builds.
        flags: spv::WriterFlags::ADJUST_COORDINATE_SPACE
            | spv::WriterFlags::LABEL_VARYINGS
            | spv::WriterFlags::CLAMP_FRAG_DEPTH,
        fake_missing_bindings: false,
        ..Default::default()
    };
    let mut hlsl_options = hlsl::Options {
        special_constants_binding,
        shader_model: hlsl::ShaderModel::V5_0,
        fake_missing_bindings: false,
        ..Default::default()
    };
    let mut sampler_count = 0;
    let mut bindings = Vec::new();
    let usage = info.get_entry_point(0);
    for (handle, var) in module.global_variables.iter() {
        let Some(binding) = var.binding else { continue };
        if binding.group != 0 {
            return Err(ShaderError::Binding(binding));
        }
        if !usage[handle].is_empty() {
            if sampled {
                use naga::{AddressSpace, ImageClass, ImageDimension, ScalarKind, TypeInner};
                let valid = match (binding.binding, &module.types[var.ty].inner) {
                    (0, TypeInner::Array { .. } | TypeInner::Struct { .. }) => {
                        matches!(var.space, AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE))
                    }
                    (
                        1 | 6..=20,
                        TypeInner::Image {
                            dim: ImageDimension::D2,
                            arrayed: true,
                            class:
                                ImageClass::Sampled {
                                    kind: ScalarKind::Float,
                                    multi: false,
                                },
                        },
                    )
                    | (2..=5, TypeInner::Sampler { comparison: false }) => true,
                    _ => false,
                };
                if !valid {
                    return Err(ShaderError::Binding(binding));
                }
            }
            bindings.push((binding.binding, var.space));
        }
        if matches!(module.types[var.ty].inner, naga::TypeInner::Sampler { .. }) {
            if binding.binding >= 16 {
                return Err(ShaderError::Binding(binding));
            }
            sampler_count += 1;
            hlsl_options.sampler_buffer_binding_map.insert(
                hlsl::SamplerIndexBufferKey { group: 0 },
                hlsl::BindTarget {
                    space: u8::MAX,
                    ..Default::default()
                },
            );
        }
        spv_options.binding_map.insert(
            binding,
            spv::BindingInfo {
                // Set zero changes per dispatch. Vulkan can retain the immutable
                // sampled descriptors in set one across frames.
                descriptor_set: u32::from(sampled && binding.binding != 0),
                binding: binding.binding,
                binding_array_size: None,
            },
        );
        hlsl_options.binding_map.insert(
            binding,
            hlsl::BindTarget {
                register: binding.binding,
                restrict_indexing: true,
                ..Default::default()
            },
        );
    }
    let pipeline = spv::PipelineOptions {
        shader_stage: stage.into(),
        entry_point: entry.into(),
    };
    let spirv = spv::write_vec(&module, &info, &spv_options, Some(&pipeline))?;
    let mut sm5 = emit_hlsl(&module, &info, &hlsl_options, sampler_count)?;
    if hlsl_options.special_constants_binding.is_some() {
        // FXC's SM5 target predates the ConstantBuffer<T> syntax.
        sm5.source = sm5.source.replace(
            "ConstantBuffer<NagaConstants> _NagaConstants: register(b0);",
            "cbuffer DrawOffsets : register(b0) { NagaConstants _NagaConstants; };",
        );
    }
    hlsl_options.shader_model = hlsl::ShaderModel::V6_6;
    let sm6 = emit_hlsl(&module, &info, &hlsl_options, sampler_count)?;
    Ok(Translation {
        workgroup_size: module
            .entry_points
            .first()
            .ok_or_else(|| ShaderError::Entry(stage, entry.into()))?
            .workgroup_size,
        stage,
        bindings,
        spirv,
        sm5,
        sm6,
    })
}

fn emit_hlsl(
    module: &naga::Module,
    info: &ModuleInfo,
    options: &hlsl::Options,
    sampler_count: usize,
) -> Result<Hlsl, ShaderError> {
    let mut source = String::new();
    // process_overrides has already isolated the requested entry point.
    let reflection =
        hlsl::Writer::new(&mut source, options, &Default::default()).write(module, info, None)?;
    let entry = reflection
        .entry_point_names
        .into_iter()
        .next()
        .ok_or_else(|| ShaderError::Validation("missing HLSL entry point".into()))??;
    if sampler_count != 0 {
        source = direct_samplers(&source, sampler_count)?;
    }
    Ok(Hlsl { source, entry })
}

// Naga 29 emits sampler heaps and an indirection buffer even for SM 5.0.
// Collapse its scalar sampler declarations to direct s-registers on both
// backends. Fail closed if Naga changes its output convention.
fn direct_samplers(source: &str, count: usize) -> Result<String, ShaderError> {
    let mut result = String::with_capacity(source.len());
    let mut rewritten = 0;
    let mut removed = 0;
    for line in source.lines() {
        if line.starts_with("SamplerState nagaSamplerHeap[")
            || line.starts_with("SamplerComparisonState nagaComparisonSamplerHeap[")
            || (line.starts_with("StructuredBuffer<uint> nagaGroup0SamplerIndexArray")
                && line.ends_with("register(t0, space255);"))
        {
            removed += 1;
            continue;
        }
        if let Some((declaration, lookup)) = line
            .strip_prefix("static const ")
            .and_then(|s| s.split_once(" = "))
            .filter(|(_, value)| {
                value.starts_with("nagaSamplerHeap[")
                    || value.starts_with("nagaComparisonSamplerHeap[")
            })
        {
            let slot = lookup
                .strip_suffix("]];")
                .and_then(|s| s.rsplit_once('['))
                .and_then(|(_, slot)| slot.parse::<u32>().ok())
                .ok_or(ShaderError::Sampler)?;
            result.push_str(&format!("{declaration} : register(s{slot});"));
            rewritten += 1;
        } else {
            result.push_str(line);
        }
        result.push('\n');
    }
    if removed != 3 || rewritten != count {
        return Err(ShaderError::Sampler);
    }
    Ok(result)
}
