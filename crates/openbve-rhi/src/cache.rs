//! Out-of-tree OS local cache root, runtime shader/PSO/ReBAR toggles, and atomic file I/O.
//!
//! All derived data lives outside `LegacyContent` and `reference/OpenBVE-master`.
use crate::hardware::RebarMode;
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// Runtime cache and upload policy configured once at startup or live via CVars/Options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheConfig {
    /// Explicit root directory (`--cache-dir` or portable `Cache/`). `None` uses OS local cache.
    pub root: Option<PathBuf>,
    /// Master toggle for disk shader, PSO, and derived asset caching.
    pub enabled: bool,
    /// Ignore precompiled `assets/shaders-bin/` and runtime disk shader cache, compiling from WGSL.
    pub shader_from_source: bool,
    /// ReBAR / DX12 `GPU_UPLOAD` policy (`--rebar auto|on|off`).
    pub rebar: RebarMode,
    /// Optional explicit directory containing precompiled `manifest.json` + `.spv`/`.dxil`/`.cso`.
    pub shader_bin_dir: Option<PathBuf>,
    /// Maximum disk quota for the cache root in MiB (default 4096 MiB).
    pub max_mib: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            root: None,
            // Tests use isolated temp directories rather than mutating the host cache.
            enabled: !cfg!(test),
            shader_from_source: false,
            rebar: RebarMode::Auto,
            shader_bin_dir: None,
            max_mib: 4096,
        }
    }
}

static CONFIG: OnceLock<RwLock<CacheConfig>> = OnceLock::new();
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn lock() -> &'static RwLock<CacheConfig> {
    CONFIG.get_or_init(|| RwLock::new(CacheConfig::default()))
}

pub fn configure(config: CacheConfig) {
    let mut guard = lock().write().unwrap_or_else(|e| e.into_inner());
    *guard = config;
}

pub fn update(f: impl FnOnce(&mut CacheConfig)) {
    let mut guard = lock().write().unwrap_or_else(|e| e.into_inner());
    f(&mut guard);
}

pub fn config() -> CacheConfig {
    lock().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// OS-standard local cache directory outside any game content tree:
/// - Windows: `%LOCALAPPDATA%\ModernBVE\cache`
/// - macOS: `~/Library/Caches/ModernBVE`
/// - Linux/Unix: `$XDG_CACHE_HOME/ModernBVE` or `~/.cache/ModernBVE`
pub fn default_cache_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|base| base.join("ModernBVE").join("cache"))
    }
    #[cfg(target_os = "macos")]
    {
        env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library").join("Caches").join("ModernBVE"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("ModernBVE"));
        }
        env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(".cache").join("ModernBVE"))
    }
}

/// Active cache root directory, honoring `--cache-dir`, portable `Cache/`, and OS defaults.
pub fn cache_root() -> Option<PathBuf> {
    let cfg = config();
    if let Some(dir) = cfg.root {
        return Some(dir);
    }
    default_cache_root()
}

pub fn shaders_dir() -> Option<PathBuf> {
    let cfg = config();
    if !cfg.enabled || cfg.shader_from_source {
        return None;
    }
    cfg.root
        .or_else(default_cache_root)
        .map(|root| root.join("shaders"))
}

pub fn pso_dir() -> Option<PathBuf> {
    let cfg = config();
    if !cfg.enabled {
        return None;
    }
    cfg.root
        .or_else(default_cache_root)
        .map(|root| root.join("pso"))
}

pub fn derived_dir() -> Option<PathBuf> {
    let cfg = config();
    if !cfg.enabled {
        return None;
    }
    cfg.root
        .or_else(default_cache_root)
        .map(|root| root.join("derived"))
}

/// Locate the precompiled `assets/shaders-bin` directory (explicit override, env var,
/// next to the executable, macOS bundle Resources, or workspace root).
pub fn shader_bin_dir() -> Option<PathBuf> {
    let cfg = config();
    if let Some(dir) = cfg.shader_bin_dir {
        return dir.join("manifest.json").is_file().then_some(dir);
    }
    if let Some(dir) = env::var_os("MODERNBVE_SHADERS_BIN").map(PathBuf::from)
        && dir.join("manifest.json").is_file()
    {
        return Some(dir);
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("assets").join("shaders-bin"));
        if let Some(parent) = dir.parent() {
            // macOS ModernBVE.app/Contents/MacOS -> ../Resources/assets/shaders-bin
            candidates.push(parent.join("Resources").join("assets").join("shaders-bin"));
            // target/debug/deps or target/release -> workspace root
            candidates.push(parent.join("assets").join("shaders-bin"));
            if let Some(grand) = parent.parent() {
                candidates.push(grand.join("assets").join("shaders-bin"));
                if let Some(great) = grand.parent() {
                    candidates.push(great.join("assets").join("shaders-bin"));
                }
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("assets").join("shaders-bin"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("manifest.json").is_file())
}

/// Write `bytes` to `path` atomically via a unique sibling temporary file and rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!("{name}.tmp.{}.{seq}", std::process::id()),
        None => format!("cache.tmp.{}.{seq}", std::process::id()),
    };
    let tmp = path.with_file_name(tmp_name);
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        // On some Windows filesystems, replace-over-existing can fail if the
        // destination was momentarily locked; retry once after removing dest.
        let _ = fs::remove_file(path);
        if let Err(retry_err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(if retry_err.kind() == io::ErrorKind::NotFound {
                err
            } else {
                retry_err
            });
        }
    }
    Ok(())
}

/// Recursively tally regular-file bytes inside `dir` (0 if absent).
pub fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bytes(&entry.path()));
        }
    }
    total
}

/// Summary of disk usage across the active cache root.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskCacheUsage {
    pub root: PathBuf,
    pub shaders_bytes: u64,
    pub pso_bytes: u64,
    pub derived_bytes: u64,
}

impl DiskCacheUsage {
    pub fn total_bytes(&self) -> u64 {
        self.shaders_bytes
            .saturating_add(self.pso_bytes)
            .saturating_add(self.derived_bytes)
    }
}

pub fn disk_usage_at(root: &Path) -> DiskCacheUsage {
    DiskCacheUsage {
        root: root.to_path_buf(),
        shaders_bytes: dir_size_bytes(&root.join("shaders")),
        pso_bytes: dir_size_bytes(&root.join("pso")),
        derived_bytes: dir_size_bytes(&root.join("derived")),
    }
}

pub fn disk_usage() -> Option<DiskCacheUsage> {
    cache_root().map(|root| disk_usage_at(&root))
}

/// Clear all cached shaders, PSOs, and derived blobs under `root` without touching
/// any user content or settings directories.
pub fn clear_at(root: &Path) -> io::Result<u64> {
    let before = disk_usage_at(root).total_bytes();
    for sub in ["shaders", "pso", "derived"] {
        let path = root.join(sub);
        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        }
    }
    // Also clean legacy Windows `%LOCALAPPDATA%\ModernBVE\shader-cache` when clearing the default root.
    if root.file_name().is_some_and(|n| n == "cache")
        && let Some(parent) = root.parent()
    {
        let legacy = parent.join("shader-cache");
        if legacy.is_dir() {
            let _ = fs::remove_dir_all(&legacy);
        }
    }
    Ok(before)
}

pub fn clear() -> io::Result<u64> {
    let Some(root) = cache_root() else {
        return Ok(0);
    };
    clear_at(&root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_cleans_up() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("sub").join("entry.bin");
        write_atomic(&file, b"first payload")?;
        assert_eq!(fs::read(&file)?, b"first payload");
        write_atomic(&file, b"second payload")?;
        assert_eq!(fs::read(&file)?, b"second payload");
        let leftovers: Vec<_> = fs::read_dir(dir.path().join("sub"))?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
        Ok(())
    }

    #[test]
    fn disk_usage_and_clear_only_touch_cache_subdirs() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("cache");
        write_atomic(&root.join("shaders").join("a.bin"), &[1u8; 64])?;
        write_atomic(&root.join("pso").join("b.pso"), &[2u8; 128])?;
        write_atomic(&root.join("derived").join("c.mbvedrv"), &[3u8; 256])?;
        let keep = dir.path().join("keep.txt");
        fs::write(&keep, b"untouched")?;
        let usage = disk_usage_at(&root);
        assert_eq!(usage.shaders_bytes, 64);
        assert_eq!(usage.pso_bytes, 128);
        assert_eq!(usage.derived_bytes, 256);
        assert_eq!(usage.total_bytes(), 448);
        let freed = clear_at(&root)?;
        assert_eq!(freed, 448);
        assert_eq!(disk_usage_at(&root).total_bytes(), 0);
        assert_eq!(fs::read(&keep)?, b"untouched");
        Ok(())
    }
}
