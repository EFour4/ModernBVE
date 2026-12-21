//! DX12 local GPU driver PSO cache backed by `ID3D12PipelineLibrary1` with
//! per-PSO `D3D12_CACHED_PIPELINE_STATE` and fresh-creation fallbacks.
use crate::{
    Result, cache,
    pso::{self, LoadPsoResult, PsoKey},
};
use std::{collections::BTreeSet, path::PathBuf, time::Instant};
use windows::{
    Win32::Graphics::Direct3D12::*,
    core::{Interface, PCWSTR},
};

pub(super) struct Dx12PsoCache {
    // Field drop order matters: `library` borrows `_backing` for its entire lifetime.
    library: Option<ID3D12PipelineLibrary1>,
    _backing: Vec<u8>,
    key: PsoKey,
    path: Option<PathBuf>,
    fallback_dir: Option<PathBuf>,
    known: BTreeSet<[u8; 32]>,
    dirty: bool,
    pub hits: u32,
    pub misses: u32,
    pub invalidations: u32,
    pub blob_bytes: u64,
    pub init_ms: f64,
}

fn is_cache_invalidation(err: &windows::core::Error) -> bool {
    // Win32 SDK winerror.h: D3D12_ERROR_ADAPTER_NOT_FOUND (0x887E0001),
    // D3D12_ERROR_DRIVER_VERSION_MISMATCH (0x887E0002).
    const ADAPTER_NOT_FOUND: windows::core::HRESULT = windows::core::HRESULT(0x887E_0001u32 as i32);
    const DRIVER_VERSION_MISMATCH: windows::core::HRESULT =
        windows::core::HRESULT(0x887E_0002u32 as i32);
    let code = err.code();
    code == DRIVER_VERSION_MISMATCH
        || code == ADAPTER_NOT_FOUND
        || code == windows::Win32::Foundation::E_INVALIDARG
}

fn wide_name(prefix: &str, hash: [u8; 32]) -> Vec<u16> {
    let hex = blake3::Hash::from_bytes(hash).to_hex();
    let mut wide: Vec<u16> = format!("{prefix}_{}", &hex.as_str()[..24])
        .encode_utf16()
        .collect();
    wide.push(0);
    wide
}

impl Dx12PsoCache {
    pub(super) fn open(device: &ID3D12Device, info: &crate::AdapterInfo) -> Self {
        let start = Instant::now();
        let manifest = crate::shader::active_manifest_digest();
        let key = PsoKey::current(
            "dx12",
            info.hardware.vendor_id,
            info.hardware.device_id,
            &info.driver,
            manifest,
        );
        let dir = cache::pso_dir();
        let path = dir.as_ref().map(|d| key.path_in(d));
        let fallback_dir = dir.as_ref().map(|d| d.join("dx12-blobs"));
        let mut backing = Vec::new();
        let mut known = BTreeSet::new();
        let mut invalidations = 0u32;

        if let Some(file) = &path {
            match pso::load_blob(file, &key) {
                LoadPsoResult::Hit(loaded) => {
                    backing = loaded.blob;
                    known = loaded.known_pipelines;
                }
                LoadPsoResult::Invalidated => {
                    invalidations += 1;
                }
                LoadPsoResult::Missing => {}
            }
        }

        let mut library = None;
        if let Ok(device1) = device.cast::<ID3D12Device1>() {
            if !backing.is_empty() {
                // SAFETY: `backing` stays pinned inside `self._backing` until after
                // `library` is dropped, upholding CreatePipelineLibrary's lifetime contract.
                let loaded =
                    unsafe { device1.CreatePipelineLibrary::<ID3D12PipelineLibrary1>(&backing) };
                match loaded {
                    Ok(lib) => {
                        library = Some(lib);
                    }
                    Err(err) => {
                        if is_cache_invalidation(&err) {
                            invalidations += 1;
                        }
                        if let Some(file) = &path {
                            let _ = std::fs::remove_file(file);
                        }
                        backing.clear();
                        known.clear();
                    }
                }
            }
            if library.is_none() {
                let empty =
                    // SAFETY: empty slice creates a new empty writable pipeline library.
                    unsafe { device1.CreatePipelineLibrary::<ID3D12PipelineLibrary1>(&[]) };
                if let Ok(lib) = empty {
                    library = Some(lib);
                }
            }
        }

        let blob_bytes = backing.len() as u64;
        Self {
            library,
            _backing: backing,
            key,
            path,
            fallback_dir,
            known,
            dirty: false,
            hits: 0,
            misses: 0,
            invalidations,
            blob_bytes,
            init_ms: start.elapsed().as_secs_f64() * 1000.,
        }
    }

    pub(super) fn load_or_create_compute(
        &mut self,
        device: &ID3D12Device,
        desc: &mut D3D12_COMPUTE_PIPELINE_STATE_DESC,
        hash: [u8; 32],
    ) -> Result<ID3D12PipelineState> {
        let name = wide_name("cs", hash);
        if let Some(lib) = &self.library {
            // SAFETY: `name` is NUL-terminated UTF-16 and `desc` holds live root signature and CS.
            if let Ok(pso) = unsafe { lib.LoadComputePipeline(PCWSTR(name.as_ptr()), desc) } {
                self.hits += 1;
                return Ok(pso);
            }
            // SAFETY: `desc` holds live root signature and validated DXIL bytecode.
            let pso: ID3D12PipelineState = unsafe { device.CreateComputePipelineState(desc)? };
            self.misses += 1;
            // SAFETY: `name` is NUL-terminated UTF-16 and `pso` is a live compute pipeline state.
            let _ = unsafe { lib.StorePipeline(PCWSTR(name.as_ptr()), &pso) };
            self.known.insert(hash);
            self.dirty = true;
            return Ok(pso);
        }

        // Fallback to individual D3D12_CACHED_PIPELINE_STATE blob if pipeline libraries are unavailable.
        let blob_path = self.individual_blob_path("cs", hash);
        if let Some(file) = &blob_path
            && let LoadPsoResult::Hit(loaded) = pso::load_blob(file, &self.key)
            && !loaded.blob.is_empty()
        {
            desc.CachedPSO = D3D12_CACHED_PIPELINE_STATE {
                pCachedBlob: loaded.blob.as_ptr().cast(),
                CachedBlobSizeInBytes: loaded.blob.len(),
            };
            // SAFETY: `loaded.blob` and `desc` bytecode outlive the synchronous PSO creation.
            let attempt: windows::core::Result<ID3D12PipelineState> =
                unsafe { device.CreateComputePipelineState(desc) };
            desc.CachedPSO = D3D12_CACHED_PIPELINE_STATE::default();
            match attempt {
                Ok(pso) => {
                    self.hits += 1;
                    return Ok(pso);
                }
                Err(err) => {
                    if is_cache_invalidation(&err) {
                        self.invalidations += 1;
                    }
                    let _ = std::fs::remove_file(file);
                }
            }
        }

        // SAFETY: fresh compute PSO creation with empty CachedPSO and live bytecode.
        let pso: ID3D12PipelineState = unsafe { device.CreateComputePipelineState(desc)? };
        self.misses += 1;
        if let Some(file) = &blob_path {
            self.save_individual_blob(file, &pso, hash);
        }
        Ok(pso)
    }

    pub(super) fn load_or_create_graphics(
        &mut self,
        device: &ID3D12Device,
        desc: &mut D3D12_GRAPHICS_PIPELINE_STATE_DESC,
        hash: [u8; 32],
    ) -> Result<ID3D12PipelineState> {
        let name = wide_name("gs", hash);
        if let Some(lib) = &self.library {
            // SAFETY: `name` is NUL-terminated UTF-16 and `desc` holds live shaders & root signature.
            if let Ok(pso) = unsafe { lib.LoadGraphicsPipeline(PCWSTR(name.as_ptr()), desc) } {
                self.hits += 1;
                return Ok(pso);
            }
            // SAFETY: `desc` holds live root signature and validated VS/PS DXIL bytecode.
            let pso: ID3D12PipelineState = unsafe { device.CreateGraphicsPipelineState(desc)? };
            self.misses += 1;
            // SAFETY: `name` is NUL-terminated UTF-16 and `pso` is a live graphics pipeline state.
            let _ = unsafe { lib.StorePipeline(PCWSTR(name.as_ptr()), &pso) };
            self.known.insert(hash);
            self.dirty = true;
            return Ok(pso);
        }

        let blob_path = self.individual_blob_path("gs", hash);
        if let Some(file) = &blob_path
            && let LoadPsoResult::Hit(loaded) = pso::load_blob(file, &self.key)
            && !loaded.blob.is_empty()
        {
            desc.CachedPSO = D3D12_CACHED_PIPELINE_STATE {
                pCachedBlob: loaded.blob.as_ptr().cast(),
                CachedBlobSizeInBytes: loaded.blob.len(),
            };
            // SAFETY: `loaded.blob` and `desc` shaders outlive the synchronous PSO creation.
            let attempt: windows::core::Result<ID3D12PipelineState> =
                unsafe { device.CreateGraphicsPipelineState(desc) };
            desc.CachedPSO = D3D12_CACHED_PIPELINE_STATE::default();
            match attempt {
                Ok(pso) => {
                    self.hits += 1;
                    return Ok(pso);
                }
                Err(err) => {
                    if is_cache_invalidation(&err) {
                        self.invalidations += 1;
                    }
                    let _ = std::fs::remove_file(file);
                }
            }
        }

        // SAFETY: fresh graphics PSO creation with empty CachedPSO and live bytecode.
        let pso: ID3D12PipelineState = unsafe { device.CreateGraphicsPipelineState(desc)? };
        self.misses += 1;
        if let Some(file) = &blob_path {
            self.save_individual_blob(file, &pso, hash);
        }
        Ok(pso)
    }

    fn individual_blob_path(&self, prefix: &str, hash: [u8; 32]) -> Option<PathBuf> {
        let dir = self.fallback_dir.as_ref()?;
        let key_hex = blake3::Hash::from_bytes(self.key.digest()).to_hex();
        let pso_hex = blake3::Hash::from_bytes(hash).to_hex();
        Some(dir.join(format!(
            "{prefix}-{}-{}.pso",
            &key_hex.as_str()[..12],
            &pso_hex.as_str()[..16]
        )))
    }

    fn save_individual_blob(
        &mut self,
        file: &std::path::Path,
        pso: &ID3D12PipelineState,
        hash: [u8; 32],
    ) {
        // SAFETY: `pso` is a live pipeline state and `GetCachedBlob` returns a COM-owned buffer.
        if let Ok(blob) = unsafe { pso.GetCachedBlob() } {
            // SAFETY: buffer pointer is valid for `GetBufferSize()` bytes for the lifetime of `blob`.
            let bytes = unsafe {
                let len = blob.GetBufferSize();
                if len == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), len)
                }
            };
            if !bytes.is_empty() {
                let mut set = BTreeSet::new();
                set.insert(hash);
                if pso::save_blob(file, &self.key, &set, bytes).is_ok() {
                    self.blob_bytes = self.blob_bytes.saturating_add(bytes.len() as u64);
                }
            }
        }
    }

    /// Serialize the pipeline library atomically to `<cache_root>/pso/`.
    pub(super) fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        let (Some(lib), Some(path)) = (&self.library, &self.path) else {
            return;
        };
        // SAFETY: `lib` is a valid pipeline library on this device.
        let size = unsafe { lib.GetSerializedSize() };
        if size == 0 {
            self.dirty = false;
            return;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: `buffer` has exactly `size` writable bytes for `Serialize`.
        if unsafe { lib.Serialize(&mut buffer) }.is_ok()
            && pso::save_blob(path, &self.key, &self.known, &buffer).is_ok()
        {
            self.blob_bytes = size as u64;
            self.dirty = false;
        }
    }
}

impl Drop for Dx12PsoCache {
    fn drop(&mut self) {
        self.flush();
        // Release the COM library before `_backing` is freed.
        self.library = None;
    }
}
