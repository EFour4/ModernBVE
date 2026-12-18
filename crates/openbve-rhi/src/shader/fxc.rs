use crate::{
    Result, RhiError,
    shader::{self, Stage, Translation},
};
use std::{ffi::CString, slice};
use windows::{
    Win32::Graphics::Direct3D::{Fxc::*, ID3DBlob},
    core::{PCSTR, s},
};

pub(crate) fn compile_sm5(translation: Translation, stage: Stage) -> Result<Vec<u8>> {
    compile_hlsl(translation.sm5, stage)
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: only compiler-owned blobs are accepted. Their byte storage
    // is immutable and remains allocated for the lifetime of the COM borrow.
    unsafe {
        let len = blob.GetBufferSize();
        if len == 0 {
            return &[];
        }
        slice::from_raw_parts(blob.GetBufferPointer().cast(), len)
    }
}

fn compile_hlsl(hlsl: shader::Hlsl, stage: Stage) -> Result<Vec<u8>> {
    // FXC's level-3 inliner expands the generated texture-array switch
    // at every gradient tap. Even 1,300 images took 97 s to compile.
    let optimization = if hlsl.source.contains("sample_array") {
        D3DCOMPILE_SKIP_OPTIMIZATION
    } else {
        D3DCOMPILE_OPTIMIZATION_LEVEL3
    };
    let entry = CString::new(hlsl.entry).map_err(|_| RhiError::Invalid("invalid shader entry"))?;
    let target = match stage {
        Stage::Vertex => s!("vs_5_0"),
        Stage::Fragment => s!("ps_5_0"),
        Stage::Compute => s!("cs_5_0"),
    };
    let (mut code, mut errors) = (None, None);
    // SAFETY: source length is in bytes, entry and target are NUL-terminated.
    // The compiler consumes all inputs synchronously and owns its output blobs.
    let result = unsafe {
        D3DCompile(
            hlsl.source.as_ptr().cast(),
            hlsl.source.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr().cast()),
            target,
            D3DCOMPILE_ENABLE_STRICTNESS | optimization,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(err) = result {
        let log = errors.as_ref().map(bytes).unwrap_or_default();
        let message = String::from_utf8_lossy(log);
        return Err(RhiError::Compile(format!(
            "{stage:?}: {err} {}",
            message.trim_end_matches('\0')
        )));
    }
    let blob = code.ok_or(RhiError::Driver("missing FXC output"))?;
    Ok(bytes(&blob).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_comparison_sampler_and_reports_fxc_diagnostics() -> Result<()> {
        let source = "
            @group(0) @binding(0) var tex: texture_depth_2d;
            @group(0) @binding(1) var pcf: sampler_comparison;
            @fragment fn ps() -> @location(0) vec4f {
                return vec4f(textureSampleCompare(tex, pcf, vec2f(0.5), 0.1));
            }";
        let mut hlsl = shader::translate(source, Stage::Fragment, "ps")?.sm5;
        let blob = compile_hlsl(hlsl.clone(), Stage::Fragment)?;
        assert!(blob.starts_with(b"DXBC"));
        hlsl.source = "#error diagnostic_probe\n".into();
        assert!(matches!(compile_hlsl(hlsl, Stage::Fragment),
            Err(RhiError::Compile(message)) if message.contains("diagnostic_probe")));
        Ok(())
    }
}
