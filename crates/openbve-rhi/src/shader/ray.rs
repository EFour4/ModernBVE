use super::{
    Capabilities, ShaderError, ShaderKind, Stage, ValidationFlags, Validator, precompiled, spv,
};

pub(crate) fn compile_ray_spirv_from_source(source: &str) -> Result<Vec<u32>, ShaderError> {
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| ShaderError::Parse(e.emit_to_string(source)))?;
    let info = Validator::new(
        ValidationFlags::all(),
        Capabilities::default() | Capabilities::RAY_QUERY,
    )
    .validate(&module)
    .map_err(|e| ShaderError::Validation(e.emit_to_string(source)))?;
    let mut options = spv::Options {
        lang_version: (1, 5),
        flags: spv::WriterFlags::empty(),
        fake_missing_bindings: false,
        ..Default::default()
    };
    for group in [0, 1] {
        options.binding_map.insert(
            naga::ResourceBinding { group, binding: 0 },
            spv::BindingInfo {
                descriptor_set: group,
                binding: 0,
                binding_array_size: None,
            },
        );
    }
    spv::write_vec(&module, &info, &options, None).map_err(ShaderError::from)
}

pub(crate) fn ray_spirv() -> crate::Result<Vec<u32>> {
    let source = include_str!("trace.wgsl");
    if let Some(hit) = precompiled::lookup(
        precompiled::TargetFormat::Spirv,
        ShaderKind::Ray,
        Stage::Compute,
        "trace_main",
        source,
    ) && let Some((words, _, _)) = hit.into_spirv_words()
    {
        return Ok(words);
    }
    let words = compile_ray_spirv_from_source(source)?;
    precompiled::record_source_compile();
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for w in &words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    precompiled::store_disk(
        precompiled::DiskShaderDesc {
            target: precompiled::TargetFormat::Spirv,
            kind: ShaderKind::Ray,
            stage: Stage::Compute,
            entry: "trace_main",
            source,
            workgroup_size: [8, 8, 1],
            bindings: &[],
        },
        &bytes,
    );
    Ok(words)
}

#[cfg(windows)]
pub(crate) fn ray_dxil() -> crate::Result<Vec<u8>> {
    let wgsl = include_str!("trace.wgsl");
    if let Some(hit) = precompiled::lookup(
        precompiled::TargetFormat::Dxil,
        ShaderKind::Ray,
        Stage::Compute,
        "trace_main",
        wgsl,
    ) && super::dxc::has_dxil_program(&hit.bytes)
    {
        return Ok(hit.bytes);
    }
    let dxc = super::find_dxc().ok_or(crate::RhiError::Driver("missing DXC"))?;
    let bytes = super::Hlsl {
        source: include_str!("trace.hlsl").into(),
        entry: "trace_main".into(),
    }
    .compile_dxil(&dxc, Stage::Compute)?;
    precompiled::record_source_compile();
    precompiled::store_disk(
        precompiled::DiskShaderDesc {
            target: precompiled::TargetFormat::Dxil,
            kind: ShaderKind::Ray,
            stage: Stage::Compute,
            entry: "trace_main",
            source: wgsl,
            workgroup_size: [8, 8, 1],
            bindings: &[],
        },
        &bytes,
    );
    Ok(bytes)
}
