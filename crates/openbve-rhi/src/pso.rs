//! Local GPU driver PSO cache container (`MBVEPSO1`), key derivation, and Khronos header validation.
//!
//! Blobs are stored under `<cache_root>/pso/` keyed by:
//! `(modernbve_version, shader_manifest_blake3, backend, vendor_id, device_id, driver_version, os_arch)`.
use crate::cache;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"MBVEPSO1";
const HEADER_FIXED_BYTES: usize = 8 + 32 + 32 + 4 + 8;

/// Identity tuple that binds a driver PSO cache file to one exact ModernBVE build,
/// shader manifest, backend, GPU model, driver version, and OS/architecture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsoKey {
    pub version: String,
    pub shader_manifest: String,
    pub backend: &'static str,
    pub vendor_id: u32,
    pub device_id: u32,
    pub driver_version: String,
    pub os_arch: String,
}

impl PsoKey {
    pub fn current(
        backend: &'static str,
        vendor_id: u32,
        device_id: u32,
        driver_version: impl Into<String>,
        shader_manifest: impl Into<String>,
    ) -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            shader_manifest: shader_manifest.into(),
            backend,
            vendor_id,
            device_id,
            driver_version: driver_version.into(),
            os_arch: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        }
    }

    /// Canonical 32-byte BLAKE3 digest of all key fields.
    pub fn digest(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(MAGIC);
        for part in [
            self.version.as_bytes(),
            self.shader_manifest.as_bytes(),
            self.backend.as_bytes(),
            &self.vendor_id.to_le_bytes(),
            &self.device_id.to_le_bytes(),
            self.driver_version.as_bytes(),
            self.os_arch.as_bytes(),
        ] {
            hasher.update(&(part.len() as u32).to_le_bytes());
            hasher.update(part);
        }
        *hasher.finalize().as_bytes()
    }

    pub fn filename(&self) -> String {
        let digest = self.digest();
        let hex = blake3::Hash::from_bytes(digest).to_hex();
        format!(
            "{}-{:04x}-{:04x}-{}.pso",
            self.backend,
            self.vendor_id,
            self.device_id,
            &hex.as_str()[..16]
        )
    }

    pub fn path_in(&self, dir: &Path) -> PathBuf {
        dir.join(self.filename())
    }
}

/// Verified PSO blob loaded from disk together with its known pipeline key hashes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedPsoBlob {
    pub known_pipelines: BTreeSet<[u8; 32]>,
    pub blob: Vec<u8>,
}

/// Result of attempting to load a persisted driver PSO blob.
#[derive(Debug, PartialEq, Eq)]
pub enum LoadPsoResult {
    Hit(LoadedPsoBlob),
    Missing,
    /// File existed but was truncated, corrupted, or belonged to another key/driver.
    Invalidated,
}

/// Read and verify a `MBVEPSO1` file. Self-heals by removing corrupt or mismatched files.
pub fn load_blob(path: &Path, key: &PsoKey) -> LoadPsoResult {
    let data = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return LoadPsoResult::Missing,
        Err(_) => {
            let _ = fs::remove_file(path);
            return LoadPsoResult::Invalidated;
        }
    };
    match parse_blob(&data, key) {
        Some(loaded) => LoadPsoResult::Hit(loaded),
        None => {
            let _ = fs::remove_file(path);
            LoadPsoResult::Invalidated
        }
    }
}

fn parse_blob(data: &[u8], key: &PsoKey) -> Option<LoadedPsoBlob> {
    if data.len() < HEADER_FIXED_BYTES {
        return None;
    }
    let rest = data.strip_prefix(MAGIC)?;
    let (stored_key, rest) = rest.split_first_chunk::<32>()?;
    if *stored_key != key.digest() {
        return None;
    }
    let (stored_hash, rest) = rest.split_first_chunk::<32>()?;
    let (entry_count_bytes, rest) = rest.split_first_chunk::<4>()?;
    let entry_count = u32::from_le_bytes(*entry_count_bytes) as usize;
    let (payload_len_bytes, rest) = rest.split_first_chunk::<8>()?;
    let payload_len = usize::try_from(u64::from_le_bytes(*payload_len_bytes)).ok()?;
    let entries_bytes = entry_count.checked_mul(32)?;
    if rest.len() != entries_bytes.checked_add(payload_len)? {
        return None;
    }
    let (entries_raw, payload) = rest.split_at_checked(entries_bytes)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(entries_raw);
    hasher.update(payload);
    if hasher.finalize().as_bytes() != stored_hash {
        return None;
    }
    let mut known_pipelines = BTreeSet::new();
    for chunk in entries_raw.as_chunks::<32>().0 {
        known_pipelines.insert(*chunk);
    }
    Some(LoadedPsoBlob {
        known_pipelines,
        blob: payload.to_vec(),
    })
}

/// Serialize and atomically write a `MBVEPSO1` file.
pub fn save_blob(
    path: &Path,
    key: &PsoKey,
    known_pipelines: &BTreeSet<[u8; 32]>,
    payload: &[u8],
) -> io::Result<()> {
    let entry_count = u32::try_from(known_pipelines.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too many PSO entries"))?;
    let payload_len = payload.len() as u64;
    let entries_bytes = known_pipelines.len().saturating_mul(32);
    let mut out = Vec::with_capacity(HEADER_FIXED_BYTES + entries_bytes + payload.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&key.digest());
    let hash_pos = out.len();
    out.extend_from_slice(&[0u8; 32]);
    out.extend_from_slice(&entry_count.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    let body_start = out.len();
    for hash in known_pipelines {
        out.extend_from_slice(hash);
    }
    out.extend_from_slice(payload);
    let body_hash = blake3::hash(&out[body_start..]);
    out[hash_pos..hash_pos + 32].copy_from_slice(body_hash.as_bytes());
    cache::write_atomic(path, &out)
}

/// Validate the Khronos `VkPipelineCacheHeaderVersionOne` binary header (32 bytes LE):
/// `headerSize >= 32`, `headerVersion == 1`, matching `vendorID`, `deviceID`, and `pipelineCacheUUID`.
pub fn validate_vk_cache_header(
    blob: &[u8],
    vendor_id: u32,
    device_id: u32,
    pipeline_cache_uuid: [u8; 16],
) -> bool {
    let Some((header, _)) = blob.split_first_chunk::<32>() else {
        return false;
    };
    let header_size = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let header_version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let blob_vendor = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let blob_device = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
    let blob_uuid = &header[16..32];
    header_size >= 32
        && (header_size as usize) <= blob.len()
        && header_version == 1
        && blob_vendor == vendor_id
        && blob_device == device_id
        && blob_uuid == pipeline_cache_uuid
}

/// Deterministic pipeline identity hash for tracking hits/misses inside a PSO cache.
pub fn pipeline_hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    *hasher.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pso_container_round_trips_and_self_heals_on_corruption_or_driver_change() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let key_a = PsoKey::current("dx12", 0x10de, 0x2c05, "32.0.16.2140", "manifest_a");
        let key_b = PsoKey::current("dx12", 0x10de, 0x2c05, "32.0.16.9999", "manifest_a");
        assert_ne!(key_a.digest(), key_b.digest());

        let path = key_a.path_in(dir.path());
        assert_eq!(load_blob(&path, &key_a), LoadPsoResult::Missing);

        let mut known = BTreeSet::new();
        known.insert(pipeline_hash(&[b"compute", b"shader_a"]));
        let payload = vec![0xABu8; 256];
        save_blob(&path, &key_a, &known, &payload)?;

        assert_eq!(
            load_blob(&path, &key_a),
            LoadPsoResult::Hit(LoadedPsoBlob {
                known_pipelines: known.clone(),
                blob: payload.clone(),
            })
        );

        // Driver version mismatch must invalidate rather than return stale data.
        assert_eq!(load_blob(&path, &key_b), LoadPsoResult::Invalidated);
        assert!(!path.exists(), "invalidated blob should be self-healed");

        // Re-save, then corrupt one payload byte and verify self-healing.
        save_blob(&path, &key_a, &known, &payload)?;
        let mut bytes = fs::read(&path)?;
        if let Some(last) = bytes.last_mut() {
            *last ^= 0xFF;
        }
        fs::write(&path, &bytes)?;
        assert_eq!(load_blob(&path, &key_a), LoadPsoResult::Invalidated);
        assert!(!path.exists());

        // Truncated header self-heals cleanly.
        fs::write(&path, b"MBVEPSO1short")?;
        assert_eq!(load_blob(&path, &key_a), LoadPsoResult::Invalidated);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn vulkan_pipeline_cache_header_validation_checks_vendor_device_and_uuid() {
        let uuid = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let mut blob = Vec::new();
        blob.extend_from_slice(&32u32.to_le_bytes());
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&0x10deu32.to_le_bytes());
        blob.extend_from_slice(&0x2c05u32.to_le_bytes());
        blob.extend_from_slice(&uuid);
        blob.extend_from_slice(&[0x55; 16]);
        assert!(validate_vk_cache_header(&blob, 0x10de, 0x2c05, uuid));
        assert!(!validate_vk_cache_header(&blob, 0x1002, 0x2c05, uuid));
        assert!(!validate_vk_cache_header(&blob, 0x10de, 0x9999, uuid));
        let mut bad_uuid = uuid;
        bad_uuid[15] ^= 1;
        assert!(!validate_vk_cache_header(&blob, 0x10de, 0x2c05, bad_uuid));
        assert!(!validate_vk_cache_header(&blob[..16], 0x10de, 0x2c05, uuid));
    }
}
