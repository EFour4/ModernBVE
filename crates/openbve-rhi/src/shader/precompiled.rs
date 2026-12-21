//! Offline precompiled shader bundle (`assets/shaders-bin/`) and local disk bytecode cache.
//!
//! Every shader is keyed by the exact BLAKE3 digest of `(kind, stage, entry, source)` so
//! editing any WGSL/HLSL file or passing `--shader-from-source` falls back cleanly to live
//! compilation without stale bytecode mismatches.
use super::{ShaderError, Stage};
use crate::cache;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

const DISK_MAGIC: &[u8; 8] = b"MBVESH01";
const MANIFEST_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ShaderKind {
    Standard,
    Dx12Vertex,
    Presentation,
    Sampled,
    Ray,
}

impl ShaderKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Dx12Vertex => "dx12_vertex",
            Self::Presentation => "presentation",
            Self::Sampled => "sampled",
            Self::Ray => "ray",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "standard" => Some(Self::Standard),
            "dx12_vertex" => Some(Self::Dx12Vertex),
            "presentation" => Some(Self::Presentation),
            "sampled" => Some(Self::Sampled),
            "ray" => Some(Self::Ray),
            _ => None,
        }
    }
}

fn stage_str(stage: Stage) -> &'static str {
    match stage {
        Stage::Vertex => "vertex",
        Stage::Fragment => "fragment",
        Stage::Compute => "compute",
    }
}

fn parse_stage(s: &str) -> Option<Stage> {
    match s {
        "vertex" => Some(Stage::Vertex),
        "fragment" => Some(Stage::Fragment),
        "compute" => Some(Stage::Compute),
        _ => None,
    }
}

/// Static shader input passed to the offline shader precompiler (`modernbve-shader-bake`).
#[derive(Clone, Debug)]
pub struct StaticShaderSpec {
    pub name: String,
    pub kind: ShaderKind,
    pub stage: Stage,
    pub entry: String,
    pub wgsl: String,
    /// Optional separate HLSL source (used for DX12 inline ray query `trace.hlsl`).
    pub dxil_hlsl: Option<String>,
    /// Skip FXC SM 5.0 output for shaders used exclusively on Vulkan/DX12 (e.g. ray tracing).
    pub emit_sm5: bool,
    /// Skip DXIL SM 6.6 output for Vulkan-only utility shaders (e.g. `mask.wgsl`).
    pub emit_dxil: bool,
}

pub type BindingList = Vec<(u32, naga::AddressSpace)>;
pub type SpirvCacheHit = (Vec<u32>, [u32; 3], BindingList);

/// Verified bytecode + reflection metadata retrieved from `assets/shaders-bin/` or disk cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedShader {
    pub bytes: Vec<u8>,
    pub workgroup_size: [u32; 3],
    pub bindings: BindingList,
}

impl CachedShader {
    pub fn into_spirv_words(self) -> Option<SpirvCacheHit> {
        if !self.bytes.len().is_multiple_of(4) || self.bytes.len() < 20 {
            return None;
        }
        let words: Vec<u32> = self
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        // SPIR-V magic number 0x07230203
        if words.first().copied() != Some(0x0723_0203) {
            return None;
        }
        Some((words, self.workgroup_size, self.bindings))
    }
}

#[derive(Clone, Debug)]
struct ArtifactRef {
    file: String,
    blake3: [u8; 32],
    size: usize,
}

#[derive(Clone, Debug)]
struct ManifestEntry {
    workgroup_size: [u32; 3],
    bindings: Vec<(u32, naga::AddressSpace)>,
    spv: Option<ArtifactRef>,
    dxil: Option<ArtifactRef>,
    cso: Option<ArtifactRef>,
}

#[derive(Clone, Debug)]
struct LoadedManifest {
    root: PathBuf,
    manifest_blake3: String,
    entries: HashMap<[u8; 32], ManifestEntry>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShaderStatsSnapshot {
    pub precompiled_hits: u32,
    pub disk_hits: u32,
    pub source_compiles: u32,
}

static PRECOMPILED_HITS: AtomicU32 = AtomicU32::new(0);
static DISK_HITS: AtomicU32 = AtomicU32::new(0);
static SOURCE_COMPILES: AtomicU32 = AtomicU32::new(0);
static MANIFEST_CACHE: OnceLock<Mutex<Option<(PathBuf, LoadedManifest)>>> = OnceLock::new();

pub fn stats_snapshot() -> ShaderStatsSnapshot {
    ShaderStatsSnapshot {
        precompiled_hits: PRECOMPILED_HITS.load(Ordering::Relaxed),
        disk_hits: DISK_HITS.load(Ordering::Relaxed),
        source_compiles: SOURCE_COMPILES.load(Ordering::Relaxed),
    }
}

pub fn record_source_compile() {
    SOURCE_COMPILES.fetch_add(1, Ordering::Relaxed);
}

/// Active manifest BLAKE3 digest for PSO cache keying (`"source"` if absent or bypassed).
pub fn active_manifest_digest() -> String {
    if cache::config().shader_from_source {
        return "source".into();
    }
    load_active_manifest().map_or_else(|| "source".into(), |m| m.manifest_blake3)
}

/// Compute the deterministic BLAKE3 key for one `(kind, stage, entry, source)` shader tuple.
pub fn source_key(kind: ShaderKind, stage: Stage, entry: &str, source: &str) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"MBVE_SHADER_KEY_V1");
    hasher.update(kind.as_str().as_bytes());
    hasher.update(&[0]);
    hasher.update(stage_str(stage).as_bytes());
    hasher.update(&[0]);
    hasher.update(entry.as_bytes());
    hasher.update(&[0]);
    hasher.update(source.as_bytes());
    *hasher.finalize().as_bytes()
}

fn encode_space(space: naga::AddressSpace) -> u8 {
    match space {
        naga::AddressSpace::Storage { access }
            if access.contains(naga::StorageAccess::LOAD | naga::StorageAccess::STORE) =>
        {
            1
        }
        naga::AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE) => 2,
        naga::AddressSpace::Storage { .. } => 3,
        naga::AddressSpace::Handle => 4,
        naga::AddressSpace::Uniform => 5,
        _ => 0,
    }
}

fn decode_space(tag: u8) -> Option<naga::AddressSpace> {
    match tag {
        1 => Some(naga::AddressSpace::Storage {
            access: naga::StorageAccess::LOAD | naga::StorageAccess::STORE,
        }),
        2 => Some(naga::AddressSpace::Storage {
            access: naga::StorageAccess::STORE,
        }),
        3 => Some(naga::AddressSpace::Storage {
            access: naga::StorageAccess::LOAD,
        }),
        4 => Some(naga::AddressSpace::Handle),
        5 => Some(naga::AddressSpace::Uniform),
        _ => None,
    }
}

fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    let hash = blake3::Hash::from_hex(s).ok()?;
    Some(*hash.as_bytes())
}

fn parse_artifact(obj: &Value) -> Option<ArtifactRef> {
    let file = obj.get("file")?.as_str()?.to_owned();
    // Reject path traversal inside a tampered manifest.
    if file.contains("..") || file.contains('/') || file.contains('\\') {
        return None;
    }
    let blake3 = parse_hex32(obj.get("blake3")?.as_str()?)?;
    let size = usize::try_from(obj.get("size")?.as_u64()?).ok()?;
    Some(ArtifactRef { file, blake3, size })
}

fn load_manifest_from(dir: &Path) -> Option<LoadedManifest> {
    let text = fs::read_to_string(dir.join("manifest.json")).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    if root.get("version")?.as_u64()? != u64::from(MANIFEST_VERSION) {
        return None;
    }
    let stored_manifest_digest = root.get("manifest_blake3")?.as_str()?.to_owned();
    let list = root.get("shaders")?.as_array()?;
    let mut entries = HashMap::with_capacity(list.len());
    let mut digest_rows: Vec<(String, String)> = Vec::with_capacity(list.len());
    for item in list {
        let name = item.get("name")?.as_str()?;
        let kind = ShaderKind::parse(item.get("kind")?.as_str()?)?;
        let stage = parse_stage(item.get("stage")?.as_str()?)?;
        let entry = item.get("entry")?.as_str()?;
        let key_hex = item.get("source_blake3")?.as_str()?;
        let key = parse_hex32(key_hex)?;
        let wg_arr = item.get("workgroup_size")?.as_array()?;
        if wg_arr.len() != 3 {
            return None;
        }
        let workgroup_size = [
            u32::try_from(wg_arr[0].as_u64()?).ok()?,
            u32::try_from(wg_arr[1].as_u64()?).ok()?,
            u32::try_from(wg_arr[2].as_u64()?).ok()?,
        ];
        let mut bindings = Vec::new();
        if let Some(arr) = item.get("bindings").and_then(Value::as_array) {
            for b in arr {
                let pair = b.as_array()?;
                if pair.len() != 2 {
                    return None;
                }
                let slot = u32::try_from(pair[0].as_u64()?).ok()?;
                let tag = u8::try_from(pair[1].as_u64()?).ok()?;
                bindings.push((slot, decode_space(tag)?));
            }
        }
        let spv = item.get("spv").and_then(parse_artifact);
        let dxil = item.get("dxil").and_then(parse_artifact);
        let cso = item.get("cso").and_then(parse_artifact);
        let row = format!(
            "{name}|{}|{}|{entry}|{key_hex}|{}|{}|{}",
            kind.as_str(),
            stage_str(stage),
            spv.as_ref()
                .map(|a| blake3::Hash::from_bytes(a.blake3).to_hex().to_string())
                .unwrap_or_default(),
            dxil.as_ref()
                .map(|a| blake3::Hash::from_bytes(a.blake3).to_hex().to_string())
                .unwrap_or_default(),
            cso.as_ref()
                .map(|a| blake3::Hash::from_bytes(a.blake3).to_hex().to_string())
                .unwrap_or_default(),
        );
        digest_rows.push((name.to_owned(), row));
        entries.insert(
            key,
            ManifestEntry {
                workgroup_size,
                bindings,
                spv,
                dxil,
                cso,
            },
        );
    }
    digest_rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"MBVE_SHADER_MANIFEST_V1");
    for (_, row) in &digest_rows {
        hasher.update(row.as_bytes());
        hasher.update(b"\n");
    }
    let computed = hasher.finalize().to_hex().to_string();
    if computed != stored_manifest_digest {
        return None;
    }
    Some(LoadedManifest {
        root: dir.to_path_buf(),
        manifest_blake3: stored_manifest_digest,
        entries,
    })
}

fn load_active_manifest() -> Option<LoadedManifest> {
    let dir = cache::shader_bin_dir()?;
    let cell = MANIFEST_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_dir, manifest)) = guard.as_ref()
        && *cached_dir == dir
    {
        return Some(manifest.clone());
    }
    let loaded = load_manifest_from(&dir)?;
    *guard = Some((dir, loaded.clone()));
    Some(loaded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetFormat {
    Spirv,
    Dxil,
    Sm5,
}

impl TargetFormat {
    const fn tag(self) -> &'static str {
        match self {
            Self::Spirv => "spv",
            Self::Dxil => "dxil",
            Self::Sm5 => "cso",
        }
    }
}

fn read_verified_artifact(root: &Path, artifact: &ArtifactRef) -> Option<Vec<u8>> {
    let bytes = fs::read(root.join(&artifact.file)).ok()?;
    if bytes.len() != artifact.size {
        return None;
    }
    if *blake3::hash(&bytes).as_bytes() != artifact.blake3 {
        return None;
    }
    Some(bytes)
}

fn disk_cache_path(dir: &Path, target: TargetFormat, key: [u8; 32]) -> PathBuf {
    let hex = blake3::Hash::from_bytes(key).to_hex();
    dir.join(format!("{}-{}.shbin", target.tag(), &hex.as_str()[..24]))
}

fn read_disk_entry(path: &Path, key: [u8; 32]) -> Option<CachedShader> {
    let data = fs::read(path).ok()?;
    let Some(parsed) = parse_disk_entry(&data, key) else {
        let _ = fs::remove_file(path);
        return None;
    };
    Some(parsed)
}

fn parse_disk_entry(data: &[u8], key: [u8; 32]) -> Option<CachedShader> {
    let rest = data.strip_prefix(DISK_MAGIC)?;
    let (stored_key, rest) = rest.split_first_chunk::<32>()?;
    if *stored_key != key {
        return None;
    }
    let (stored_hash, rest) = rest.split_first_chunk::<32>()?;
    let (wg_bytes, rest) = rest.split_first_chunk::<12>()?;
    let workgroup_size = [
        u32::from_le_bytes([wg_bytes[0], wg_bytes[1], wg_bytes[2], wg_bytes[3]]),
        u32::from_le_bytes([wg_bytes[4], wg_bytes[5], wg_bytes[6], wg_bytes[7]]),
        u32::from_le_bytes([wg_bytes[8], wg_bytes[9], wg_bytes[10], wg_bytes[11]]),
    ];
    let (bind_count_bytes, rest) = rest.split_first_chunk::<4>()?;
    let bind_count = u32::from_le_bytes(*bind_count_bytes) as usize;
    let bind_bytes_len = bind_count.checked_mul(5)?;
    let (bind_raw, rest) = rest.split_at_checked(bind_bytes_len)?;
    let (payload_len_bytes, payload) = rest.split_first_chunk::<4>()?;
    let payload_len = u32::from_le_bytes(*payload_len_bytes) as usize;
    if payload.len() != payload_len {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(wg_bytes);
    hasher.update(bind_count_bytes);
    hasher.update(bind_raw);
    hasher.update(payload_len_bytes);
    hasher.update(payload);
    if hasher.finalize().as_bytes() != stored_hash {
        return None;
    }
    let mut bindings = Vec::with_capacity(bind_count);
    for chunk in bind_raw.as_chunks::<5>().0 {
        let slot = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        bindings.push((slot, decode_space(chunk[4])?));
    }
    Some(CachedShader {
        bytes: payload.to_vec(),
        workgroup_size,
        bindings,
    })
}

fn write_disk_entry(
    path: &Path,
    key: [u8; 32],
    workgroup_size: [u32; 3],
    bindings: &[(u32, naga::AddressSpace)],
    bytes: &[u8],
) {
    let Ok(bind_count) = u32::try_from(bindings.len()) else {
        return;
    };
    let Ok(payload_len) = u32::try_from(bytes.len()) else {
        return;
    };
    let mut out = Vec::with_capacity(8 + 32 + 32 + 12 + 4 + bindings.len() * 5 + 4 + bytes.len());
    out.extend_from_slice(DISK_MAGIC);
    out.extend_from_slice(&key);
    let hash_pos = out.len();
    out.extend_from_slice(&[0u8; 32]);
    let body_start = out.len();
    for dim in workgroup_size {
        out.extend_from_slice(&dim.to_le_bytes());
    }
    out.extend_from_slice(&bind_count.to_le_bytes());
    for &(slot, space) in bindings {
        out.extend_from_slice(&slot.to_le_bytes());
        out.push(encode_space(space));
    }
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(bytes);
    let digest = blake3::hash(&out[body_start..]);
    out[hash_pos..hash_pos + 32].copy_from_slice(digest.as_bytes());
    let _ = cache::write_atomic(path, &out);
}

/// Look up precompiled bytecode from `assets/shaders-bin/` first, then `<cache_root>/shaders/`.
pub fn lookup(
    target: TargetFormat,
    kind: ShaderKind,
    stage: Stage,
    entry: &str,
    source: &str,
) -> Option<CachedShader> {
    if cache::config().shader_from_source {
        return None;
    }
    let key = source_key(kind, stage, entry, source);
    if let Some(manifest) = load_active_manifest()
        && let Some(item) = manifest.entries.get(&key)
    {
        let artifact = match target {
            TargetFormat::Spirv => item.spv.as_ref(),
            TargetFormat::Dxil => item.dxil.as_ref(),
            TargetFormat::Sm5 => item.cso.as_ref(),
        };
        if let Some(artifact) = artifact
            && let Some(bytes) = read_verified_artifact(&manifest.root, artifact)
        {
            PRECOMPILED_HITS.fetch_add(1, Ordering::Relaxed);
            return Some(CachedShader {
                bytes,
                workgroup_size: item.workgroup_size,
                bindings: item.bindings.clone(),
            });
        }
    }
    if let Some(dir) = cache::shaders_dir() {
        let path = disk_cache_path(&dir, target, key);
        if let Some(hit) = read_disk_entry(&path, key) {
            DISK_HITS.fetch_add(1, Ordering::Relaxed);
            return Some(hit);
        }
    }
    None
}

pub struct DiskShaderDesc<'a> {
    pub target: TargetFormat,
    pub kind: ShaderKind,
    pub stage: Stage,
    pub entry: &'a str,
    pub source: &'a str,
    pub workgroup_size: [u32; 3],
    pub bindings: &'a [(u32, naga::AddressSpace)],
}

/// Store a runtime-compiled shader into `<cache_root>/shaders/` for warm subsequent launches.
pub fn store_disk(desc: DiskShaderDesc<'_>, bytes: &[u8]) {
    let Some(dir) = cache::shaders_dir() else {
        return;
    };
    let key = source_key(desc.kind, desc.stage, desc.entry, desc.source);
    let path = disk_cache_path(&dir, desc.target, key);
    write_disk_entry(&path, key, desc.workgroup_size, desc.bindings, bytes);
}

/// Verify an existing `assets/shaders-bin/` directory: manifest digest and every artifact digest.
pub fn verify_bundle(dir: &Path) -> Result<usize, ShaderError> {
    let manifest = load_manifest_from(dir)
        .ok_or_else(|| ShaderError::Validation("invalid or tampered shader manifest".into()))?;
    for entry in manifest.entries.values() {
        for artifact in [entry.spv.as_ref(), entry.dxil.as_ref(), entry.cso.as_ref()]
            .into_iter()
            .flatten()
        {
            if read_verified_artifact(dir, artifact).is_none() {
                return Err(ShaderError::Validation(format!(
                    "shader artifact digest mismatch: {}",
                    artifact.file
                )));
            }
        }
    }
    Ok(manifest.entries.len())
}

/// Static shaders owned by `openbve-rhi`.
pub fn static_shaders() -> Vec<StaticShaderSpec> {
    let mut list = vec![
        StaticShaderSpec {
            name: "rhi_fullscreen_vs".into(),
            kind: ShaderKind::Standard,
            stage: Stage::Vertex,
            entry: "fullscreen".into(),
            wgsl: super::FULLSCREEN.into(),
            dxil_hlsl: None,
            emit_sm5: true,
            emit_dxil: true,
        },
        StaticShaderSpec {
            name: "rhi_mask_cs".into(),
            kind: ShaderKind::Standard,
            stage: Stage::Compute,
            entry: "mask".into(),
            wgsl: include_str!("../vulkan/mask.wgsl").into(),
            dxil_hlsl: None,
            emit_sm5: false,
            emit_dxil: false,
        },
        StaticShaderSpec {
            name: "rhi_ray_trace_cs".into(),
            kind: ShaderKind::Ray,
            stage: Stage::Compute,
            entry: "trace_main".into(),
            wgsl: include_str!("trace.wgsl").into(),
            dxil_hlsl: Some(include_str!("trace.hlsl").into()),
            emit_sm5: false,
            emit_dxil: true,
        },
    ];
    #[cfg(windows)]
    list.push(StaticShaderSpec {
        name: "rhi_repack_cs".into(),
        kind: ShaderKind::Standard,
        stage: Stage::Compute,
        entry: "repack".into(),
        wgsl: include_str!("../dx12/repack.wgsl").into(),
        dxil_hlsl: None,
        emit_sm5: false,
        emit_dxil: true,
    });
    list
}

/// Result summary from offline precompilation.
#[derive(Clone, Debug)]
pub struct BakeSummary {
    pub shaders: usize,
    pub spv_count: usize,
    pub dxil_count: usize,
    pub cso_count: usize,
    pub manifest_blake3: String,
}

struct BakedOne {
    name: String,
    row: String,
    json: Value,
    has_spv: bool,
    has_dxil: bool,
    has_cso: bool,
}

fn bake_one(
    out_dir: &Path,
    spec: &StaticShaderSpec,
    dxc: Option<&Path>,
    spirv_only: bool,
    existing: Option<&LoadedManifest>,
) -> Result<BakedOne, ShaderError> {
    let key = source_key(spec.kind, spec.stage, &spec.entry, &spec.wgsl);
    let key_hex = blake3::Hash::from_bytes(key).to_hex().to_string();

    // Incremental fast path: reuse verified artifacts when source digest matches.
    let need_dxil = spec.emit_dxil && dxc.is_some();
    let need_cso = cfg!(windows) && !spirv_only && spec.emit_sm5;
    if let Some(prev) = existing
        && let Some(item) = prev.entries.get(&key)
        && let Some(spv) = &item.spv
        && read_verified_artifact(&prev.root, spv).is_some()
        && (!need_dxil
            || item
                .dxil
                .as_ref()
                .is_some_and(|a| read_verified_artifact(&prev.root, a).is_some()))
        && (!need_cso
            || item
                .cso
                .as_ref()
                .is_some_and(|a| read_verified_artifact(&prev.root, a).is_some()))
    {
        let spv_hash = blake3::Hash::from_bytes(spv.blake3).to_hex().to_string();
        let dxil_meta = item.dxil.as_ref().map(|a| {
            (
                a.file.clone(),
                blake3::Hash::from_bytes(a.blake3).to_hex().to_string(),
                a.size,
            )
        });
        let cso_meta = item.cso.as_ref().map(|a| {
            (
                a.file.clone(),
                blake3::Hash::from_bytes(a.blake3).to_hex().to_string(),
                a.size,
            )
        });
        return Ok(build_baked_record(
            spec,
            &key_hex,
            item.workgroup_size,
            &item.bindings,
            (&spv.file, &spv_hash, spv.size),
            dxil_meta,
            cso_meta,
        ));
    }

    let (spv_bytes, workgroup_size, bindings, translated_opt) = match spec.kind {
        ShaderKind::Ray => {
            let words = super::ray::compile_ray_spirv_from_source(&spec.wgsl)?;
            let mut bytes = Vec::with_capacity(words.len() * 4);
            for w in words {
                bytes.extend_from_slice(&w.to_le_bytes());
            }
            (bytes, [8, 8, 1], Vec::new(), None)
        }
        kind => {
            let translated = match kind {
                ShaderKind::Standard | ShaderKind::Presentation => {
                    super::translate(&spec.wgsl, spec.stage, &spec.entry)?
                }
                ShaderKind::Sampled => {
                    super::translate_stage(&spec.wgsl, Stage::Compute, &spec.entry, None, true)?
                }
                ShaderKind::Dx12Vertex => super::translate_stage(
                    &spec.wgsl,
                    Stage::Vertex,
                    &spec.entry,
                    Some(naga::back::hlsl::BindTarget::default()),
                    false,
                )?,
                ShaderKind::Ray => {
                    return Err(ShaderError::Validation("unexpected ray shader kind".into()));
                }
            };
            let mut bytes = Vec::with_capacity(translated.spirv.len() * 4);
            for w in &translated.spirv {
                bytes.extend_from_slice(&w.to_le_bytes());
            }
            let wg = translated.workgroup_size;
            let bindings = translated.bindings.clone();
            (bytes, wg, bindings, Some(translated))
        }
    };

    let spv_file = format!("{}.spv", spec.name);
    cache::write_atomic(&out_dir.join(&spv_file), &spv_bytes)?;
    let spv_hash = blake3::hash(&spv_bytes).to_hex().to_string();

    let dxil_meta = if spec.emit_dxil
        && let Some(compiler) = dxc
    {
        let dxil_bytes = if let Some(hlsl) = &spec.dxil_hlsl {
            super::Hlsl {
                source: hlsl.clone(),
                entry: spec.entry.clone(),
            }
            .compile_dxil_uncached(compiler, spec.stage)?
        } else if let Some(tr) = &translated_opt {
            tr.sm6.compile_dxil_uncached(compiler, spec.stage)?
        } else {
            Vec::new()
        };
        if !dxil_bytes.is_empty() {
            let file = format!("{}.dxil", spec.name);
            cache::write_atomic(&out_dir.join(&file), &dxil_bytes)?;
            let hash = blake3::hash(&dxil_bytes).to_hex().to_string();
            Some((file, hash, dxil_bytes.len()))
        } else {
            None
        }
    } else {
        None
    };

    #[cfg(windows)]
    let cso_meta = if !spirv_only
        && spec.emit_sm5
        && let Some(tr) = &translated_opt
    {
        let cso_bytes = super::fxc::compile_hlsl_raw(&tr.sm5, spec.stage)
            .map_err(|e| ShaderError::Dxc(e.to_string()))?;
        let file = format!("{}.cso", spec.name);
        cache::write_atomic(&out_dir.join(&file), &cso_bytes)?;
        let hash = blake3::hash(&cso_bytes).to_hex().to_string();
        Some((file, hash, cso_bytes.len()))
    } else {
        None
    };
    #[cfg(not(windows))]
    let cso_meta: Option<(String, String, usize)> = None;

    Ok(build_baked_record(
        spec,
        &key_hex,
        workgroup_size,
        &bindings,
        (&spv_file, &spv_hash, spv_bytes.len()),
        dxil_meta,
        cso_meta,
    ))
}

fn build_baked_record(
    spec: &StaticShaderSpec,
    key_hex: &str,
    workgroup_size: [u32; 3],
    bindings: &[(u32, naga::AddressSpace)],
    (spv_file, spv_hash, spv_size): (&str, &str, usize),
    dxil_meta: Option<(String, String, usize)>,
    cso_meta: Option<(String, String, usize)>,
) -> BakedOne {
    let row = format!(
        "{}|{}|{}|{}|{key_hex}|{spv_hash}|{}|{}",
        spec.name,
        spec.kind.as_str(),
        stage_str(spec.stage),
        spec.entry,
        dxil_meta.as_ref().map(|m| m.1.as_str()).unwrap_or_default(),
        cso_meta.as_ref().map(|m| m.1.as_str()).unwrap_or_default(),
    );
    let encoded_bindings: Vec<Value> = bindings
        .iter()
        .map(|&(slot, space)| json!([slot, encode_space(space)]))
        .collect();
    let mut obj = serde_json::Map::new();
    obj.insert("name".into(), json!(spec.name));
    obj.insert("kind".into(), json!(spec.kind.as_str()));
    obj.insert("stage".into(), json!(stage_str(spec.stage)));
    obj.insert("entry".into(), json!(spec.entry));
    obj.insert("source_blake3".into(), json!(key_hex));
    obj.insert("workgroup_size".into(), json!(workgroup_size));
    obj.insert("bindings".into(), Value::Array(encoded_bindings));
    obj.insert(
        "spv".into(),
        json!({ "file": spv_file, "blake3": spv_hash, "size": spv_size }),
    );
    let has_dxil = dxil_meta.is_some();
    let has_cso = cso_meta.is_some();
    if let Some((file, hash, size)) = dxil_meta {
        obj.insert(
            "dxil".into(),
            json!({ "file": file, "blake3": hash, "size": size }),
        );
    }
    if let Some((file, hash, size)) = cso_meta {
        obj.insert(
            "cso".into(),
            json!({ "file": file, "blake3": hash, "size": size }),
        );
    }
    BakedOne {
        name: spec.name.clone(),
        row,
        json: Value::Object(obj),
        has_spv: true,
        has_dxil,
        has_cso,
    }
}

/// Deterministically precompile `specs` in parallel into `out_dir` (`.spv`, `.dxil`, `.cso`, `manifest.json`).
pub fn bake_all(
    out_dir: &Path,
    specs: &[StaticShaderSpec],
    dxc_override: Option<&Path>,
    spirv_only: bool,
) -> Result<BakeSummary, ShaderError> {
    fs::create_dir_all(out_dir)?;
    let dxc = if spirv_only {
        None
    } else {
        dxc_override.map(PathBuf::from).or_else(super::find_dxc)
    };
    let existing = load_manifest_from(out_dir);
    let mut ordered = specs.to_vec();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));

    let next_index = std::sync::atomic::AtomicUsize::new(0);
    let workers = crate::hardware::loading_workers().min(ordered.len().max(1));
    let results: Mutex<Vec<Result<BakedOne, ShaderError>>> =
        Mutex::new(Vec::with_capacity(ordered.len()));

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let ordered = &ordered;
            let next_index = &next_index;
            let results = &results;
            let dxc = dxc.as_deref();
            let existing = existing.as_ref();
            scope.spawn(move || {
                loop {
                    let i = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(spec) = ordered.get(i) else {
                        break;
                    };
                    let outcome = bake_one(out_dir, spec, dxc, spirv_only, existing);
                    results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(outcome);
                }
            });
        }
    });

    let mut baked = Vec::with_capacity(ordered.len());
    for item in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
        baked.push(item?);
    }
    baked.sort_by(|a, b| a.name.cmp(&b.name));

    let mut spv_count = 0usize;
    let mut dxil_count = 0usize;
    let mut cso_count = 0usize;
    let mut shader_json = Vec::with_capacity(baked.len());
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"MBVE_SHADER_MANIFEST_V1");
    for item in baked {
        spv_count += usize::from(item.has_spv);
        dxil_count += usize::from(item.has_dxil);
        cso_count += usize::from(item.has_cso);
        hasher.update(item.row.as_bytes());
        hasher.update(b"\n");
        shader_json.push(item.json);
    }
    let manifest_blake3 = hasher.finalize().to_hex().to_string();

    let manifest = json!({
        "version": MANIFEST_VERSION,
        "manifest_blake3": manifest_blake3,
        "shaders": shader_json,
    });
    let text = serde_json::to_string_pretty(&manifest)
        .map_err(|e| ShaderError::Validation(e.to_string()))?;
    cache::write_atomic(&out_dir.join("manifest.json"), text.as_bytes())?;

    Ok(BakeSummary {
        shaders: ordered.len(),
        spv_count,
        dxil_count,
        cso_count,
        manifest_blake3,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_bake_manifest_verifies_and_detects_tampering() -> Result<(), ShaderError> {
        let dir = tempfile::tempdir()?;
        let specs = vec![StaticShaderSpec {
            name: "test_add_cs".into(),
            kind: ShaderKind::Standard,
            stage: Stage::Compute,
            entry: "main".into(),
            wgsl: "@group(0) @binding(0) var<storage, read_write> data: array<u32>;\n@compute @workgroup_size(1) fn main() { data[0] = data[0] + 1u; }".into(),
            dxil_hlsl: None,
            emit_sm5: false,
            emit_dxil: false,
        }];
        let summary = bake_all(dir.path(), &specs, None, true)?;
        assert_eq!(summary.shaders, 1);
        assert_eq!(summary.spv_count, 1);
        assert_eq!(verify_bundle(dir.path())?, 1);

        // Corrupt the compiled .spv and confirm digest verification rejects it.
        let spv_path = dir.path().join("test_add_cs.spv");
        let mut bytes = fs::read(&spv_path)?;
        if let Some(last) = bytes.last_mut() {
            *last ^= 0x55;
        }
        fs::write(&spv_path, bytes)?;
        assert!(verify_bundle(dir.path()).is_err());
        Ok(())
    }

    #[test]
    fn disk_shader_entry_self_heals_on_corruption() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let key = source_key(ShaderKind::Standard, Stage::Compute, "main", "wgsl");
        let path = disk_cache_path(dir.path(), TargetFormat::Spirv, key);
        let payload = [
            0x03u8, 0x02, 0x23, 0x07, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
        ];
        write_disk_entry(
            &path,
            key,
            [64, 1, 1],
            &[(
                0,
                naga::AddressSpace::Storage {
                    access: naga::StorageAccess::LOAD | naga::StorageAccess::STORE,
                },
            )],
            &payload,
        );
        let loaded = read_disk_entry(&path, key);
        assert!(loaded.is_some());
        if let Some(hit) = loaded {
            assert_eq!(hit.workgroup_size, [64, 1, 1]);
            assert_eq!(hit.bytes, payload);
        }
        // Corrupt a byte: self-heals by returning None and removing file.
        let mut raw = fs::read(&path)?;
        if let Some(b) = raw.last_mut() {
            *b ^= 0xFF;
        }
        fs::write(&path, raw)?;
        assert!(read_disk_entry(&path, key).is_none());
        assert!(!path.exists());
        Ok(())
    }
}
