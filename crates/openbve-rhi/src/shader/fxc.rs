use crate::{
    Result, RhiError,
    shader::{self, Stage, Translation},
};
use std::{
    collections::HashMap,
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    slice,
    sync::{Mutex, OnceLock},
};
use windows::{
    Win32::Graphics::Direct3D::{Fxc::*, ID3DBlob},
    core::{PCSTR, s},
};

const DISK_CACHE_MAGIC: &[u8; 8] = b"MBVESM51";

fn cache_dir() -> Option<PathBuf> {
    crate::cache::shaders_dir()
}

fn fnv1a64(parts: &[&[u8]]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for &byte in *part {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn disk_cache_path(dir: &Path, stage: Stage, flags: u32, entry: &str, source: &str) -> PathBuf {
    let stage_tag = match stage {
        Stage::Vertex => "vs",
        Stage::Fragment => "ps",
        Stage::Compute => "cs",
    };
    let flags_bytes = flags.to_le_bytes();
    let hash = fnv1a64(&[
        stage_tag.as_bytes(),
        &flags_bytes,
        entry.as_bytes(),
        source.as_bytes(),
    ]);
    dir.join(format!(
        "sm5-{stage_tag}-{flags:08x}-{hash:016x}-{}.bin",
        source.len()
    ))
}

fn read_disk_cache(path: &Path, entry: &str, source: &str) -> Option<Vec<u8>> {
    let data = fs::read(path).ok()?;
    let rest = data.strip_prefix(DISK_CACHE_MAGIC)?;
    let (entry_len, rest) = rest.split_first_chunk::<4>()?;
    let entry_len = u32::from_le_bytes(*entry_len) as usize;
    let (cached_entry, rest) = rest.split_at_checked(entry_len)?;
    if cached_entry != entry.as_bytes() {
        return None;
    }
    let (source_len, rest) = rest.split_first_chunk::<4>()?;
    let source_len = u32::from_le_bytes(*source_len) as usize;
    let (cached_source, dxbc) = rest.split_at_checked(source_len)?;
    if cached_source != source.as_bytes() || !dxbc.starts_with(b"DXBC") {
        return None;
    }
    Some(dxbc.to_vec())
}

fn write_disk_cache(path: &Path, entry: &str, source: &str, dxbc: &[u8]) {
    let Some(parent) = path.parent() else {
        return;
    };
    let Ok(entry_len) = u32::try_from(entry.len()) else {
        return;
    };
    let Ok(source_len) = u32::try_from(source.len()) else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let mut payload =
        Vec::with_capacity(DISK_CACHE_MAGIC.len() + 8 + entry.len() + source.len() + dxbc.len());
    payload.extend_from_slice(DISK_CACHE_MAGIC);
    payload.extend_from_slice(&entry_len.to_le_bytes());
    payload.extend_from_slice(entry.as_bytes());
    payload.extend_from_slice(&source_len.to_le_bytes());
    payload.extend_from_slice(source.as_bytes());
    payload.extend_from_slice(dxbc);
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if fs::write(&tmp, &payload).is_ok() {
        let _ = fs::rename(&tmp, path).or_else(|_| {
            let _ = fs::remove_file(&tmp);
            Ok::<(), std::io::Error>(())
        });
    }
}

pub(crate) fn compile_sm5(translation: Translation, stage: Stage) -> Result<Vec<u8>> {
    compile_hlsl(translation.sm5, stage)
}

pub(crate) fn compile_hlsl_raw(hlsl: &shader::Hlsl, stage: Stage) -> Result<Vec<u8>> {
    compile_hlsl(hlsl.clone(), stage)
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

type Sm5CacheKey = (Stage, String, String);
type Sm5Cache = Mutex<HashMap<Sm5CacheKey, Vec<u8>>>;

fn compile_hlsl(hlsl: shader::Hlsl, stage: Stage) -> Result<Vec<u8>> {
    static CACHE: OnceLock<Sm5Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (stage, hlsl.entry.clone(), hlsl.source.clone());
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(hit);
    }
    // FXC's level-3 inliner expands the generated texture-array switch
    // at every gradient tap. Even 1,300 images took 97 s to compile.
    let sampled = hlsl.source.contains("sample_array");
    let optimization = if sampled {
        D3DCOMPILE_SKIP_OPTIMIZATION
    } else {
        D3DCOMPILE_OPTIMIZATION_LEVEL3
    };
    let flags = D3DCOMPILE_ENABLE_STRICTNESS | optimization;
    let disk_path = (sampled && !cfg!(test))
        .then(cache_dir)
        .flatten()
        .map(|dir| disk_cache_path(&dir, stage, flags, &hlsl.entry, &hlsl.source));
    if let Some(path) = &disk_path
        && let Some(hit) = read_disk_cache(path, &hlsl.entry, &hlsl.source)
    {
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, hit.clone());
        return Ok(hit);
    }
    let entry =
        CString::new(hlsl.entry.as_str()).map_err(|_| RhiError::Invalid("invalid shader entry"))?;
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
            flags,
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
    let compiled = bytes(&blob).to_vec();
    if let Some(path) = &disk_path {
        write_disk_cache(path, &hlsl.entry, &hlsl.source, &compiled);
    }
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, compiled.clone());
    Ok(compiled)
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
        let cached = compile_hlsl(hlsl.clone(), Stage::Fragment)?;
        assert_eq!(blob, cached);
        let dir = tempfile::tempdir().map_err(|e| RhiError::Compile(e.to_string()))?;
        let path = disk_cache_path(dir.path(), Stage::Fragment, 1, &hlsl.entry, &hlsl.source);
        write_disk_cache(&path, &hlsl.entry, &hlsl.source, &blob);
        assert_eq!(
            read_disk_cache(&path, &hlsl.entry, &hlsl.source),
            Some(blob)
        );
        assert_eq!(read_disk_cache(&path, &hlsl.entry, "different"), None);
        hlsl.source = "#error diagnostic_probe\n".into();
        assert!(matches!(compile_hlsl(hlsl, Stage::Fragment),
            Err(RhiError::Compile(message)) if message.contains("diagnostic_probe")));
        Ok(())
    }
}
