use super::{Capabilities, ShaderError, ValidationFlags, Validator, spv};

pub(crate) fn ray_spirv() -> crate::Result<Vec<u32>> {
    let source = include_str!("trace.wgsl");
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
    Ok(spv::write_vec(&module, &info, &options, None).map_err(ShaderError::from)?)
}

#[cfg(windows)]
pub(crate) fn ray_dxil() -> crate::Result<Vec<u8>> {
    let dxc = super::find_dxc().ok_or(crate::RhiError::Driver("missing DXC"))?;
    Ok(super::Hlsl {
        source: include_str!("trace.hlsl").into(),
        entry: "trace_main".into(),
    }
    .compile_dxil(&dxc, super::Stage::Compute)?)
}
