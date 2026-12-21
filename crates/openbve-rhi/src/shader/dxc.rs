use super::{ShaderError, Stage, Translation};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};

/// Prefer the portable compiler/validator pair, then DXC, PATH and the Windows SDK.
pub fn find_dxc() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Ok(exe) = env::current_exe() {
        let dll = exe.with_file_name("dxcompiler.dll");
        if dll.is_file() && exe.with_file_name("dxil.dll").is_file() {
            return Some(dll);
        }
    }
    if let Some(path) = env::var_os("DXC").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let name = if cfg!(windows) { "dxc.exe" } else { "dxc" };
    if let Some(path) = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|p| p.is_file())
    }) {
        return Some(path);
    }
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
    fs::read_dir(sdk)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|dir| {
            let version = dir
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let exe = dir.path().join("x64/dxc.exe");
            exe.is_file().then_some((version, exe))
        })
        .max()
        .map(|(_, exe)| exe)
}

impl Translation {
    /// Compile the SM 6.6 stage with DXC and its default DXIL validator.
    /// Pin the compiler path for reproducible builds across machines.
    pub fn compile_dxil(&self, compiler: &Path) -> Result<Vec<u8>, ShaderError> {
        self.sm6.compile_dxil(compiler, self.stage)
    }
}

type DxilCacheKey = (PathBuf, Stage, String, String);
type DxilCache = Mutex<HashMap<DxilCacheKey, Vec<u8>>>;

impl super::Hlsl {
    pub(crate) fn compile_dxil(
        &self,
        compiler: &Path,
        stage: Stage,
    ) -> Result<Vec<u8>, ShaderError> {
        static CACHE: OnceLock<DxilCache> = OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        let key = (
            compiler.to_path_buf(),
            stage,
            self.entry.clone(),
            self.source.clone(),
        );
        if let Some(hit) = cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(hit);
        }
        let bytes = self.compile_dxil_uncached(compiler, stage)?;
        cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, bytes.clone());
        Ok(bytes)
    }

    pub(crate) fn compile_dxil_uncached(
        &self,
        compiler: &Path,
        stage: Stage,
    ) -> Result<Vec<u8>, ShaderError> {
        let profile = match stage {
            Stage::Vertex => "vs_6_6",
            Stage::Fragment => "ps_6_6",
            Stage::Compute => "cs_6_6",
        };
        #[cfg(windows)]
        if compiler
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            return validate(native::compile(
                compiler,
                &self.source,
                &self.entry,
                profile,
            )?);
        }
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("shader.hlsl"), &self.source)?;
        // A fixed relative source name keeps the random directory out of metadata.
        let output = Command::new(fs::canonicalize(compiler)?)
            .current_dir(dir.path())
            .args([
                "-T",
                profile,
                "-E",
                &self.entry,
                "-HV",
                "2018",
                "-O3",
                "-Ges",
                "-Fo",
                "shader.dxil",
                "shader.hlsl",
            ])
            .output()?;
        if !output.status.success() {
            return Err(ShaderError::Dxc(format!(
                "{}\n{}{}",
                output.status,
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            )));
        }
        validate(fs::read(dir.path().join("shader.dxil"))?)
    }
}

fn validate(bytes: Vec<u8>) -> Result<Vec<u8>, ShaderError> {
    // Both legacy FXC and DXC containers use the DXBC signature.
    // Require a DXIL program part in the container's part directory.
    if !has_dxil_program(&bytes) {
        return Err(ShaderError::Dxc("invalid DXIL container".into()));
    }
    Ok(bytes)
}

#[cfg(windows)]
mod native;

pub(crate) fn has_dxil_program(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"DXBC") {
        return false;
    }
    let Some(header) = bytes.get(28..) else {
        return false;
    };
    let mut words = header
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes);
    let Some(count) = words.next() else {
        return false;
    };
    words.take(count as usize).any(|offset| {
        bytes
            .get(offset as usize..)
            .is_some_and(|part| part.starts_with(b"DXIL") && part.get(16..20) == Some(b"DXIL"))
    })
}
