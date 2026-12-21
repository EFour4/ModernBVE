//! Vulkan 1.3 `VkPipelineCache` persistence with Khronos header validation
//! (`vendorID`, `deviceID`, `pipelineCacheUUID`) and atomic disk serialization.
use crate::{
    cache,
    pso::{self, LoadPsoResult, PsoKey},
};
use ash::vk;
use std::{collections::BTreeSet, path::PathBuf, time::Instant};

pub(super) struct VulkanPsoCache {
    pub handle: vk::PipelineCache,
    key: PsoKey,
    path: Option<PathBuf>,
    vendor_id: u32,
    device_id: u32,
    uuid: [u8; 16],
    known: BTreeSet<[u8; 32]>,
    dirty: bool,
    pub hits: u32,
    pub misses: u32,
    pub invalidations: u32,
    pub blob_bytes: u64,
    pub init_ms: f64,
}

impl VulkanPsoCache {
    pub(super) fn open(
        device: &ash::Device,
        props: &vk::PhysicalDeviceProperties,
        driver: &str,
    ) -> Self {
        let start = Instant::now();
        let manifest = crate::shader::active_manifest_digest();
        let key = PsoKey::current("vulkan", props.vendor_id, props.device_id, driver, manifest);
        let path = cache::pso_dir().map(|dir| key.path_in(&dir));
        let mut initial = Vec::new();
        let mut known = BTreeSet::new();
        let mut invalidations = 0u32;

        if let Some(file) = &path {
            match pso::load_blob(file, &key) {
                LoadPsoResult::Hit(loaded) => {
                    if pso::validate_vk_cache_header(
                        &loaded.blob,
                        props.vendor_id,
                        props.device_id,
                        props.pipeline_cache_uuid,
                    ) {
                        initial = loaded.blob;
                        known = loaded.known_pipelines;
                    } else {
                        invalidations += 1;
                        let _ = std::fs::remove_file(file);
                    }
                }
                LoadPsoResult::Invalidated => {
                    invalidations += 1;
                }
                LoadPsoResult::Missing => {}
            }
        }

        let info = if initial.is_empty() {
            vk::PipelineCacheCreateInfo::default()
        } else {
            vk::PipelineCacheCreateInfo::default().initial_data(&initial)
        };
        // SAFETY: `device` is live and `initial` (if non-empty) passed Khronos header validation.
        let handle = match unsafe { device.create_pipeline_cache(&info, None) } {
            Ok(cache) => cache,
            Err(_) => {
                if !initial.is_empty() {
                    invalidations += 1;
                    known.clear();
                    initial.clear();
                }
                // SAFETY: creating an empty fallback pipeline cache with no initial data.
                unsafe {
                    device
                        .create_pipeline_cache(&vk::PipelineCacheCreateInfo::default(), None)
                        .unwrap_or(vk::PipelineCache::null())
                }
            }
        };

        Self {
            handle,
            key,
            path,
            vendor_id: props.vendor_id,
            device_id: props.device_id,
            uuid: props.pipeline_cache_uuid,
            known,
            dirty: false,
            hits: 0,
            misses: 0,
            invalidations,
            blob_bytes: initial.len() as u64,
            init_ms: start.elapsed().as_secs_f64() * 1000.,
        }
    }

    pub(super) fn record_pipeline(&mut self, hash: [u8; 32]) {
        if self.known.contains(&hash) {
            self.hits += 1;
        } else {
            self.misses += 1;
            self.known.insert(hash);
            self.dirty = true;
        }
    }

    pub(super) fn flush(&mut self, device: &ash::Device) {
        if !self.dirty || self.handle == vk::PipelineCache::null() {
            return;
        }
        let Some(path) = &self.path else {
            return;
        };
        // SAFETY: `self.handle` is a valid pipeline cache owned by `device`.
        let Ok(bytes) = (unsafe { device.get_pipeline_cache_data(self.handle) }) else {
            return;
        };
        if bytes.is_empty()
            || !pso::validate_vk_cache_header(&bytes, self.vendor_id, self.device_id, self.uuid)
        {
            return;
        }
        if pso::save_blob(path, &self.key, &self.known, &bytes).is_ok() {
            self.blob_bytes = bytes.len() as u64;
            self.dirty = false;
        }
    }

    pub(super) fn destroy(&mut self, device: &ash::Device) {
        self.flush(device);
        if self.handle != vk::PipelineCache::null() {
            // SAFETY: all pipeline creations referencing `self.handle` have completed.
            unsafe { device.destroy_pipeline_cache(self.handle, None) };
            self.handle = vk::PipelineCache::null();
        }
    }
}
