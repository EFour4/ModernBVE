//! Out-of-tree, read-only-content-safe derived asset cache (`MBVEDRV1`).
//!
//! Stores LZ4-compressed, BLAKE3-verified derived blobs (meshlets/LODs and texture mip chains)
//! outside `LegacyContent` and `reference/OpenBVE-master`, paired with an atomic metadata index
//! `(canonical_path_hash, byte_len, mtime_utc_ns -> asset_content_blake3)` and bounded LRU quota.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Binary container magic for derived asset entries.
pub const DERIVED_MAGIC: [u8; 8] = *b"MBVEDRV1";
/// Current binary container header version.
pub const DERIVED_HEADER_VERSION: u32 = 1;
/// Fixed header size in bytes:
/// magic(8) + version(4) + endian_arch(4) + key_digest(32)
/// + uncompressed_len(8) + compressed_len(8) + payload_blake3(32).
pub const DERIVED_HEADER_BYTES: usize = 96;
/// Safety cap for a single derived blob payload (512 MiB) to prevent OOM on corrupt headers.
const MAX_PAYLOAD_BYTES: usize = 512 << 20;

const INDEX_MAGIC: [u8; 8] = *b"MBVEIDX1";
const INDEX_VERSION: u32 = 1;
const INDEX_ENTRY_BYTES: usize = 32 + 8 + 16 + 32; // path_hash + byte_len + mtime_ns + content_blake3
const LRU_TOUCH_INTERVAL: Duration = Duration::from_secs(60);

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
static GLOBAL_STORE: OnceLock<RwLock<Option<Arc<DerivedStore>>>> = OnceLock::new();

static STAT_GEOM_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_GEOM_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_MIP_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_MIP_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_INDEX_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_INDEX_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_CORRUPT_HEALS: AtomicU64 = AtomicU64::new(0);
static STAT_BYTES_READ: AtomicU64 = AtomicU64::new(0);
static STAT_BYTES_WRITTEN: AtomicU64 = AtomicU64::new(0);
static STAT_EVICTED_FILES: AtomicU64 = AtomicU64::new(0);
static STAT_EVICTED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Compile-time endianness, pointer width, and CPU architecture tag stored in every `MBVEDRV1` header.
pub const fn endian_arch_tag() -> [u8; 4] {
    let endian = if cfg!(target_endian = "little") {
        b'L'
    } else {
        b'B'
    };
    let bits = if cfg!(target_pointer_width = "64") {
        64
    } else {
        32
    };
    let (a0, a1) = if cfg!(target_arch = "x86_64") {
        (b'x', b'6')
    } else if cfg!(target_arch = "aarch64") {
        (b'a', b'6')
    } else if cfg!(target_arch = "x86") {
        (b'x', b'8')
    } else if cfg!(target_arch = "arm") {
        (b'a', b'3')
    } else {
        (b'?', b'?')
    };
    [endian, bits, a0, a1]
}

/// Content-addressed key for derived cache blobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DerivedKey {
    pub schema_version: u32,
    pub asset_content_blake3: [u8; 32],
    pub params_hash: [u8; 32],
    pub lod_policy_version: u32,
}

impl DerivedKey {
    pub fn digest(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"MBVEDRV1-KEY");
        hasher.update(&self.schema_version.to_le_bytes());
        hasher.update(&self.asset_content_blake3);
        hasher.update(&self.params_hash);
        hasher.update(&self.lod_policy_version.to_le_bytes());
        *hasher.finalize().as_bytes()
    }

    pub fn hex_digest(&self) -> String {
        hex_encode(&self.digest())
    }
}

/// Sub-bucket separating derived geometry and derived texture mip blobs on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivedBucket {
    Geometry,
    Mips,
}

impl DerivedBucket {
    pub const fn dir_name(self) -> &'static str {
        match self {
            Self::Geometry => "geom",
            Self::Mips => "mips",
        }
    }
}

/// Process-wide derived asset cache counters for telemetry, logs, and `cache.status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DerivedStats {
    pub geom_hits: u64,
    pub geom_misses: u64,
    pub mip_hits: u64,
    pub mip_misses: u64,
    pub index_hits: u64,
    pub index_misses: u64,
    pub corrupt_heals: u64,
    pub bytes_read: u64,
    pub bytes_written: u64,
    pub evicted_files: u64,
    pub evicted_bytes: u64,
}

pub fn global_stats() -> DerivedStats {
    DerivedStats {
        geom_hits: STAT_GEOM_HITS.load(Ordering::Relaxed),
        geom_misses: STAT_GEOM_MISSES.load(Ordering::Relaxed),
        mip_hits: STAT_MIP_HITS.load(Ordering::Relaxed),
        mip_misses: STAT_MIP_MISSES.load(Ordering::Relaxed),
        index_hits: STAT_INDEX_HITS.load(Ordering::Relaxed),
        index_misses: STAT_INDEX_MISSES.load(Ordering::Relaxed),
        corrupt_heals: STAT_CORRUPT_HEALS.load(Ordering::Relaxed),
        bytes_read: STAT_BYTES_READ.load(Ordering::Relaxed),
        bytes_written: STAT_BYTES_WRITTEN.load(Ordering::Relaxed),
        evicted_files: STAT_EVICTED_FILES.load(Ordering::Relaxed),
        evicted_bytes: STAT_EVICTED_BYTES.load(Ordering::Relaxed),
    }
}

pub fn reset_global_stats() {
    STAT_GEOM_HITS.store(0, Ordering::Relaxed);
    STAT_GEOM_MISSES.store(0, Ordering::Relaxed);
    STAT_MIP_HITS.store(0, Ordering::Relaxed);
    STAT_MIP_MISSES.store(0, Ordering::Relaxed);
    STAT_INDEX_HITS.store(0, Ordering::Relaxed);
    STAT_INDEX_MISSES.store(0, Ordering::Relaxed);
    STAT_CORRUPT_HEALS.store(0, Ordering::Relaxed);
    STAT_BYTES_READ.store(0, Ordering::Relaxed);
    STAT_BYTES_WRITTEN.store(0, Ordering::Relaxed);
    STAT_EVICTED_FILES.store(0, Ordering::Relaxed);
    STAT_EVICTED_BYTES.store(0, Ordering::Relaxed);
}

fn global_lock() -> &'static RwLock<Option<Arc<DerivedStore>>> {
    GLOBAL_STORE.get_or_init(|| RwLock::new(None))
}

/// Configure or disable the process-wide derived cache store rooted at `<cache_root>/derived`.
pub fn configure_global(derived_dir: Option<PathBuf>) {
    let store = derived_dir.map(|dir| Arc::new(DerivedStore::open(dir)));
    let mut guard = global_lock().write().unwrap_or_else(|e| e.into_inner());
    *guard = store;
}

/// Obtain the active process-wide derived cache store, if enabled.
pub fn global() -> Option<Arc<DerivedStore>> {
    global_lock()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Persist the global metadata fast-index to disk if dirty.
pub fn flush_global() -> io::Result<()> {
    if let Some(store) = global() {
        store.flush_index()?;
    }
    Ok(())
}

/// Drop in-memory metadata index entries after the on-disk cache root is cleared.
pub fn clear_global_index() {
    if let Some(store) = global() {
        store.clear_memory_index();
    }
}

/// Summary of an LRU disk quota prune pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub evicted_files: u64,
    pub evicted_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IndexedFile {
    byte_len: u64,
    mtime_utc_ns: u128,
    content_blake3: [u8; 32],
}

/// Thread-safe derived asset cache store rooted at a single `<cache_root>/derived` directory.
pub struct DerivedStore {
    root: PathBuf,
    index: RwLock<HashMap<[u8; 32], IndexedFile>>,
    index_dirty: AtomicBool,
    local_geom_hits: AtomicU64,
    local_geom_misses: AtomicU64,
    local_mip_hits: AtomicU64,
    local_mip_misses: AtomicU64,
    local_index_hits: AtomicU64,
    local_index_misses: AtomicU64,
    local_corrupt_heals: AtomicU64,
}

impl DerivedStore {
    /// Open or initialize a derived cache store at `root` (loading `index.bin` if intact).
    pub fn open(root: PathBuf) -> Self {
        let loaded = load_index_file(&root.join("index.bin"));
        Self {
            root,
            index: RwLock::new(loaded),
            index_dirty: AtomicBool::new(false),
            local_geom_hits: AtomicU64::new(0),
            local_geom_misses: AtomicU64::new(0),
            local_mip_hits: AtomicU64::new(0),
            local_mip_misses: AtomicU64::new(0),
            local_index_hits: AtomicU64::new(0),
            local_index_misses: AtomicU64::new(0),
            local_corrupt_heals: AtomicU64::new(0),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn stats(&self) -> DerivedStats {
        DerivedStats {
            geom_hits: self.local_geom_hits.load(Ordering::Relaxed),
            geom_misses: self.local_geom_misses.load(Ordering::Relaxed),
            mip_hits: self.local_mip_hits.load(Ordering::Relaxed),
            mip_misses: self.local_mip_misses.load(Ordering::Relaxed),
            index_hits: self.local_index_hits.load(Ordering::Relaxed),
            index_misses: self.local_index_misses.load(Ordering::Relaxed),
            corrupt_heals: self.local_corrupt_heals.load(Ordering::Relaxed),
            bytes_read: STAT_BYTES_READ.load(Ordering::Relaxed),
            bytes_written: STAT_BYTES_WRITTEN.load(Ordering::Relaxed),
            evicted_files: STAT_EVICTED_FILES.load(Ordering::Relaxed),
            evicted_bytes: STAT_EVICTED_BYTES.load(Ordering::Relaxed),
        }
    }

    pub fn clear_memory_index(&self) {
        let mut map = self.index.write().unwrap_or_else(|e| e.into_inner());
        map.clear();
        self.index_dirty.store(false, Ordering::Release);
    }

    /// Return the exact filesystem path for a bucket + key entry.
    pub fn entry_path(&self, bucket: DerivedBucket, key: &DerivedKey) -> PathBuf {
        let hex = key.hex_digest();
        let shard = &hex[..2];
        self.root
            .join(bucket.dir_name())
            .join(shard)
            .join(format!("{hex}.mbvedrv"))
    }

    /// Resolve a source asset's BLAKE3 content hash using the fast metadata index
    /// `(canonical_path_hash, byte_len, mtime_utc_ns -> asset_content_blake3)`.
    ///
    /// Strictly read-only against the source file: never modifies permissions,
    /// contents, or timestamps in `LegacyContent`.
    pub fn content_hash_for_file(&self, path: &Path) -> io::Result<[u8; 32]> {
        let meta = fs::metadata(path)?;
        let byte_len = meta.len();
        let mtime_utc_ns = system_time_ns(meta.modified().unwrap_or(UNIX_EPOCH));
        let path_hash = canonical_path_hash(path);

        {
            let guard = self.index.read().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.get(&path_hash)
                && entry.byte_len == byte_len
                && entry.mtime_utc_ns == mtime_utc_ns
            {
                self.local_index_hits.fetch_add(1, Ordering::Relaxed);
                STAT_INDEX_HITS.fetch_add(1, Ordering::Relaxed);
                return Ok(entry.content_blake3);
            }
        }

        let content_blake3 = hash_file_read_only(path)?;
        {
            let mut guard = self.index.write().unwrap_or_else(|e| e.into_inner());
            guard.insert(
                path_hash,
                IndexedFile {
                    byte_len,
                    mtime_utc_ns,
                    content_blake3,
                },
            );
        }
        self.index_dirty.store(true, Ordering::Release);
        self.local_index_misses.fetch_add(1, Ordering::Relaxed);
        STAT_INDEX_MISSES.fetch_add(1, Ordering::Relaxed);
        Ok(content_blake3)
    }

    /// Persist the metadata fast-index atomically to `<derived_dir>/index.bin` if updated.
    pub fn flush_index(&self) -> io::Result<()> {
        if !self.index_dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let snapshot: Vec<([u8; 32], IndexedFile)> = {
            let guard = self.index.read().unwrap_or_else(|e| e.into_inner());
            guard.iter().map(|(&k, &v)| (k, v)).collect()
        };
        let encoded = encode_index(&snapshot);
        if let Err(err) = write_atomic(&self.root.join("index.bin"), &encoded) {
            self.index_dirty.store(true, Ordering::Release);
            return Err(err);
        }
        Ok(())
    }

    /// Read and verify a derived entry. Corrupt or truncated files are deleted immediately
    /// (self-healing) and `Ok(None)` is returned so the caller regenerates and overwrites them.
    pub fn get(&self, bucket: DerivedBucket, key: &DerivedKey) -> Option<Vec<u8>> {
        let path = self.entry_path(bucket, key);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                self.record_miss(bucket);
                return None;
            }
        };
        match decode_container(&bytes, key) {
            Ok(payload) => {
                STAT_BYTES_READ.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                self.record_hit(bucket);
                refresh_lru_mtime(&path);
                Some(payload)
            }
            Err(_) => {
                let _ = fs::remove_file(&path);
                self.local_corrupt_heals.fetch_add(1, Ordering::Relaxed);
                STAT_CORRUPT_HEALS.fetch_add(1, Ordering::Relaxed);
                self.record_miss(bucket);
                None
            }
        }
    }

    /// Compress and atomically write a derived payload under `<derived_dir>/<bucket>/...`.
    pub fn put(&self, bucket: DerivedBucket, key: &DerivedKey, payload: &[u8]) -> io::Result<()> {
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "derived cache payload exceeds 512 MiB limit",
            ));
        }
        let encoded = encode_container(key, payload);
        let path = self.entry_path(bucket, key);
        write_atomic(&path, &encoded)?;
        STAT_BYTES_WRITTEN.fetch_add(encoded.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    fn record_hit(&self, bucket: DerivedBucket) {
        match bucket {
            DerivedBucket::Geometry => {
                self.local_geom_hits.fetch_add(1, Ordering::Relaxed);
                STAT_GEOM_HITS.fetch_add(1, Ordering::Relaxed);
            }
            DerivedBucket::Mips => {
                self.local_mip_hits.fetch_add(1, Ordering::Relaxed);
                STAT_MIP_HITS.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn record_miss(&self, bucket: DerivedBucket) {
        match bucket {
            DerivedBucket::Geometry => {
                self.local_geom_misses.fetch_add(1, Ordering::Relaxed);
                STAT_GEOM_MISSES.fetch_add(1, Ordering::Relaxed);
            }
            DerivedBucket::Mips => {
                self.local_mip_misses.fetch_add(1, Ordering::Relaxed);
                STAT_MIP_MISSES.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Encode a payload into the versioned `MBVEDRV1` binary container with LZ4 compression and BLAKE3 checksum.
pub fn encode_container(key: &DerivedKey, payload: &[u8]) -> Vec<u8> {
    let key_digest = key.digest();
    let payload_hash = blake3::hash(payload);
    let compressed = lz4_flex::block::compress(payload);
    let mut out = Vec::with_capacity(DERIVED_HEADER_BYTES + compressed.len());
    out.extend_from_slice(&DERIVED_MAGIC);
    out.extend_from_slice(&DERIVED_HEADER_VERSION.to_le_bytes());
    out.extend_from_slice(&endian_arch_tag());
    out.extend_from_slice(&key_digest);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&(compressed.len() as u64).to_le_bytes());
    out.extend_from_slice(payload_hash.as_bytes());
    out.extend_from_slice(&compressed);
    out
}

/// Verify and decode an `MBVEDRV1` binary container.
pub fn decode_container(bytes: &[u8], expected_key: &DerivedKey) -> Result<Vec<u8>, &'static str> {
    if bytes.len() < DERIVED_HEADER_BYTES {
        return Err("truncated derived cache header");
    }
    if bytes[0..8] != DERIVED_MAGIC {
        return Err("invalid derived cache magic");
    }
    let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if version != DERIVED_HEADER_VERSION {
        return Err("derived cache header version mismatch");
    }
    if bytes[12..16] != endian_arch_tag() {
        return Err("derived cache endian/arch tag mismatch");
    }
    if bytes[16..48] != expected_key.digest() {
        return Err("derived cache key digest mismatch");
    }
    let uncompressed_len = u64::from_le_bytes([
        bytes[48], bytes[49], bytes[50], bytes[51], bytes[52], bytes[53], bytes[54], bytes[55],
    ]);
    let compressed_len = u64::from_le_bytes([
        bytes[56], bytes[57], bytes[58], bytes[59], bytes[60], bytes[61], bytes[62], bytes[63],
    ]);
    let Ok(uncompressed_len) = usize::try_from(uncompressed_len) else {
        return Err("derived cache uncompressed length overflow");
    };
    let Ok(compressed_len) = usize::try_from(compressed_len) else {
        return Err("derived cache compressed length overflow");
    };
    if uncompressed_len > MAX_PAYLOAD_BYTES {
        return Err("derived cache payload exceeds limit");
    }
    let compressed = &bytes[DERIVED_HEADER_BYTES..];
    if compressed.len() != compressed_len {
        return Err("derived cache truncated payload");
    }
    let payload = lz4_flex::block::decompress(compressed, uncompressed_len)
        .map_err(|_| "derived cache LZ4 decompression failed")?;
    if payload.len() != uncompressed_len {
        return Err("derived cache decompressed size mismatch");
    }
    let actual_hash = blake3::hash(&payload);
    if actual_hash.as_bytes() != &bytes[64..96] {
        return Err("derived cache payload BLAKE3 checksum mismatch");
    }
    Ok(payload)
}

/// Enforce an LRU disk quota across `shaders/`, `pso/`, and `derived/` under `cache_root`
/// (or directly inside `cache_root` if pointed at a standalone derived directory).
/// Evicts oldest-modified entries first until total bytes are `<= max_bytes`.
pub fn prune_lru(cache_root: &Path, max_bytes: u64) -> io::Result<PruneReport> {
    let mut files = Vec::new();
    let subdirs = [
        cache_root.join("shaders"),
        cache_root.join("pso"),
        cache_root.join("derived"),
    ];
    let has_standard_layout = subdirs.iter().any(|dir| dir.is_dir());
    if has_standard_layout {
        for dir in &subdirs {
            if dir.is_dir() {
                collect_evictable_files(dir, &mut files);
            }
        }
    } else if cache_root.is_dir() {
        collect_evictable_files(cache_root, &mut files);
    }

    let before_bytes: u64 = files.iter().map(|entry| entry.size).sum();
    if before_bytes <= max_bytes {
        return Ok(PruneReport {
            before_bytes,
            after_bytes: before_bytes,
            evicted_files: 0,
            evicted_bytes: 0,
        });
    }

    // Oldest modified first; tie-break by path for deterministic eviction.
    files.sort_unstable_by(|a, b| {
        a.mtime_ns
            .cmp(&b.mtime_ns)
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut current = before_bytes;
    let mut evicted_files = 0u64;
    let mut evicted_bytes = 0u64;
    for entry in files {
        if current <= max_bytes {
            break;
        }
        if fs::remove_file(&entry.path).is_ok() {
            current = current.saturating_sub(entry.size);
            evicted_files = evicted_files.saturating_add(1);
            evicted_bytes = evicted_bytes.saturating_add(entry.size);
            if let Some(parent) = entry.path.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    STAT_EVICTED_FILES.fetch_add(evicted_files, Ordering::Relaxed);
    STAT_EVICTED_BYTES.fetch_add(evicted_bytes, Ordering::Relaxed);
    Ok(PruneReport {
        before_bytes,
        after_bytes: current,
        evicted_files,
        evicted_bytes,
    })
}

struct EvictableFile {
    path: PathBuf,
    size: u64,
    mtime_ns: u128,
}

fn collect_evictable_files(dir: &Path, out: &mut Vec<EvictableFile>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_evictable_files(&path, out);
        } else if meta.is_file() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "index.bin" || name.contains(".tmp.") {
                continue;
            }
            let mtime_ns = system_time_ns(meta.modified().unwrap_or(UNIX_EPOCH));
            out.push(EvictableFile {
                path,
                size: meta.len(),
                mtime_ns,
            });
        }
    }
}

fn refresh_lru_mtime(path: &Path) {
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    let Ok(modified) = meta.modified() else {
        return;
    };
    let now = SystemTime::now();
    if now
        .duration_since(modified)
        .is_ok_and(|age| age >= LRU_TOUCH_INTERVAL)
        && let Ok(file) = fs::OpenOptions::new().write(true).open(path)
    {
        let _ = file.set_modified(now);
    }
}

fn hash_file_read_only(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Stable path hash independent of relative working directory differences.
pub fn canonical_path_hash(path: &Path) -> [u8; 32] {
    let normalized = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = normalized.to_string_lossy();
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"MBVEPATH1");
    #[cfg(windows)]
    {
        let lowered = text.replace('\\', "/").to_ascii_lowercase();
        hasher.update(lowered.as_bytes());
    }
    #[cfg(not(windows))]
    {
        hasher.update(text.as_bytes());
    }
    *hasher.finalize().as_bytes()
}

fn system_time_ns(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

fn encode_index(entries: &[([u8; 32], IndexedFile)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + entries.len() * INDEX_ENTRY_BYTES + 32);
    out.extend_from_slice(&INDEX_MAGIC);
    out.extend_from_slice(&INDEX_VERSION.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for &(path_hash, info) in entries {
        out.extend_from_slice(&path_hash);
        out.extend_from_slice(&info.byte_len.to_le_bytes());
        out.extend_from_slice(&info.mtime_utc_ns.to_le_bytes());
        out.extend_from_slice(&info.content_blake3);
    }
    let checksum = blake3::hash(&out);
    out.extend_from_slice(checksum.as_bytes());
    out
}

fn load_index_file(path: &Path) -> HashMap<[u8; 32], IndexedFile> {
    let Ok(bytes) = fs::read(path) else {
        return HashMap::new();
    };
    if bytes.len() < 16 + 32 || bytes[0..8] != INDEX_MAGIC {
        let _ = fs::remove_file(path);
        return HashMap::new();
    }
    let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let expected_len = match 16usize
        .checked_add(count.saturating_mul(INDEX_ENTRY_BYTES))
        .and_then(|n| n.checked_add(32))
    {
        Some(len) => len,
        None => {
            let _ = fs::remove_file(path);
            return HashMap::new();
        }
    };
    if version != INDEX_VERSION || bytes.len() != expected_len {
        let _ = fs::remove_file(path);
        return HashMap::new();
    }
    let body = &bytes[..bytes.len() - 32];
    let checksum = blake3::hash(body);
    if checksum.as_bytes() != &bytes[bytes.len() - 32..] {
        let _ = fs::remove_file(path);
        return HashMap::new();
    }
    let mut map = HashMap::with_capacity(count);
    for chunk in body[16..].as_chunks::<INDEX_ENTRY_BYTES>().0 {
        let mut path_hash = [0u8; 32];
        path_hash.copy_from_slice(&chunk[0..32]);
        let byte_len = u64::from_le_bytes([
            chunk[32], chunk[33], chunk[34], chunk[35], chunk[36], chunk[37], chunk[38], chunk[39],
        ]);
        let mtime_utc_ns = u128::from_le_bytes([
            chunk[40], chunk[41], chunk[42], chunk[43], chunk[44], chunk[45], chunk[46], chunk[47],
            chunk[48], chunk[49], chunk[50], chunk[51], chunk[52], chunk[53], chunk[54], chunk[55],
        ]);
        let mut content_blake3 = [0u8; 32];
        content_blake3.copy_from_slice(&chunk[56..88]);
        map.insert(
            path_hash,
            IndexedFile {
                byte_len,
                mtime_utc_ns,
                content_blake3,
            },
        );
    }
    map
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => format!("{name}.tmp.{}.{seq}", std::process::id()),
        None => format!("derived.tmp.{}.{seq}", std::process::id()),
    };
    let tmp = path.with_file_name(tmp_name);
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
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

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key(tag: u8) -> DerivedKey {
        DerivedKey {
            schema_version: 1,
            asset_content_blake3: [tag; 32],
            params_hash: [tag.wrapping_add(1); 32],
            lod_policy_version: 1,
        }
    }

    #[test]
    fn container_roundtrip_and_corrupt_self_healing() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = DerivedStore::open(dir.path().join("derived"));
        let key = sample_key(0x2A);
        let payload: Vec<u8> = (0..65_536u32)
            .map(|i| (i.wrapping_mul(31) & 0xff) as u8)
            .collect();

        assert!(store.get(DerivedBucket::Geometry, &key).is_none());
        store.put(DerivedBucket::Geometry, &key, &payload)?;
        let restored = store
            .get(DerivedBucket::Geometry, &key)
            .ok_or_else(|| io::Error::other("expected cache hit"))?;
        assert_eq!(restored, payload);

        // Corrupt a byte inside the compressed payload and verify self-healing removes the bad file.
        let path = store.entry_path(DerivedBucket::Geometry, &key);
        let mut raw = fs::read(&path)?;
        let last = raw.len().saturating_sub(1);
        raw[last] ^= 0x5A;
        fs::write(&path, &raw)?;
        assert!(store.get(DerivedBucket::Geometry, &key).is_none());
        assert!(!path.exists(), "corrupt entry must be deleted on self-heal");
        assert!(store.stats().corrupt_heals >= 1);

        // Truncated header must also self-heal cleanly.
        fs::write(&path, b"MBVEDRV1short")?;
        assert!(store.get(DerivedBucket::Geometry, &key).is_none());
        assert!(
            !path.exists(),
            "truncated entry must be deleted on self-heal"
        );

        // Overwriting after self-heal succeeds cleanly.
        store.put(DerivedBucket::Geometry, &key, &payload)?;
        assert_eq!(store.get(DerivedBucket::Geometry, &key), Some(payload));
        Ok(())
    }

    #[test]
    fn metadata_index_skips_rehash_and_detects_edits_read_only() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let content_dir = dir.path().join("LegacyContent");
        fs::create_dir_all(&content_dir)?;
        let asset = content_dir.join("station.b3d");
        fs::write(&asset, b"CreateMeshBuilder\nVertex 0,0,0\n")?;
        let orig_meta = fs::metadata(&asset)?;
        let orig_mtime = orig_meta.modified()?;

        let derived_dir = dir.path().join("cache").join("derived");
        let store1 = DerivedStore::open(derived_dir.clone());
        let h1 = store1.content_hash_for_file(&asset)?;
        assert_eq!(store1.stats().index_misses, 1);
        assert_eq!(store1.stats().index_hits, 0);
        store1.flush_index()?;

        // Warm reopen: unchanged file hits metadata index without re-hashing.
        let store2 = DerivedStore::open(derived_dir.clone());
        let h2 = store2.content_hash_for_file(&asset)?;
        assert_eq!(h1, h2);
        assert_eq!(store2.stats().index_hits, 1);
        assert_eq!(store2.stats().index_misses, 0);

        // Verify source file remained strictly untouched (same mtime and length).
        let after_meta = fs::metadata(&asset)?;
        assert_eq!(after_meta.modified()?, orig_mtime);
        assert_eq!(after_meta.len(), orig_meta.len());

        // Edit the source file: index must detect the change immediately.
        fs::write(&asset, b"CreateMeshBuilder\nVertex 1,2,3\nAddFace 0,1,2\n")?;
        let h3 = store2.content_hash_for_file(&asset)?;
        assert_ne!(h3, h1);
        assert_eq!(store2.stats().index_misses, 1);
        Ok(())
    }

    #[test]
    fn lru_quota_evicts_oldest_entries_first() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("cache");
        let derived = root.join("derived");
        let store = DerivedStore::open(derived);
        let payload = vec![0xABu8; 32 * 1024];

        let mut paths = Vec::new();
        let base_time = SystemTime::now()
            .checked_sub(Duration::from_secs(600))
            .unwrap_or(UNIX_EPOCH);
        for i in 0..5u8 {
            let key = sample_key(i + 1);
            // Make each payload uncompressible enough to occupy predictable disk bytes.
            let data: Vec<u8> = payload
                .iter()
                .enumerate()
                .map(|(j, _)| ((j.wrapping_mul(17 + usize::from(i))) ^ (j >> 3)) as u8)
                .collect();
            store.put(DerivedBucket::Mips, &key, &data)?;
            let path = store.entry_path(DerivedBucket::Mips, &key);
            let file = fs::OpenOptions::new().write(true).open(&path)?;
            file.set_modified(base_time + Duration::from_secs(u64::from(i) * 60))?;
            paths.push(path);
        }

        let single_len = fs::metadata(&paths[0])?.len();
        let quota = single_len * 2 + 512;
        let report = prune_lru(&root, quota)?;
        assert!(report.evicted_files >= 3);
        assert!(report.after_bytes <= quota);
        // Oldest entries evicted, newest 2 entries retained.
        assert!(!paths[0].exists());
        assert!(!paths[1].exists());
        assert!(!paths[2].exists());
        assert!(paths[3].exists());
        assert!(paths[4].exists());
        Ok(())
    }
}
