//! Stage F (Part 1 & Part 2) integration tests:
//! - Offline shader bundle digest verification & tampering detection
//! - DX12 & Vulkan driver PSO cache cold->warm hit, flush, and corrupt blob self-healing
//! - ReBAR / DX12 GPU_UPLOAD linear buffer routing, zero-readback integrity, and VRAM tally balance
use openbve_rhi::{
    AdapterPreference, BufferKind, BufferUpload, CommandEncoder, Device, FeatureLevel,
    HardwareCapabilities, IndexedIndirect, Queue, RebarMode, RebarUploadMode, RhiError, Shader,
    cache::{self, CacheConfig},
    shader::{self, bake_all, verify_bundle},
};
use std::sync::Mutex;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

static CACHE_LOCK: Mutex<()> = Mutex::new(());

struct CacheGuard(CacheConfig);
impl CacheGuard {
    fn set(cfg: CacheConfig) -> Self {
        let prev = cache::config();
        cache::configure(cfg);
        Self(prev)
    }
}
impl Drop for CacheGuard {
    fn drop(&mut self) {
        cache::configure(self.0.clone());
    }
}

const INCREMENT_WGSL: &str = "
@group(0) @binding(0) var<storage, read_write> data: array<u32>;
@compute @workgroup_size(64) fn inc(@builtin(global_invocation_id) id: vec3u) {
    if (id.x < arrayLength(&data)) {
        data[id.x] = data[id.x] + 7u;
    }
}";

fn verify_linear_roundtrip<D: Device>(
    device: &D,
    expect_rebar: Option<RebarUploadMode>,
) -> openbve_rhi::Result<()> {
    let baseline = device.memory_report().unwrap_or_default();
    let input: Vec<u32> = (0..4096u32).collect();
    let storage = device.create_buffer(BufferKind::Storage, &input)?;
    let indices = device.create_buffer(BufferKind::Index, &[0, 1, 2, 2, 3, 0])?;
    let indirect = device.create_indirect_batch(&[IndexedIndirect {
        index_count: 6,
        instance_count: 1,
        first_index: 0,
        base_vertex: 0,
        first_instance: 0,
    }])?;

    // Streamed BufferUpload exercises upload_words across multiple chunks.
    let mut upload = BufferUpload::default();
    let mut streamed = None;
    let chunk_source: Vec<u32> = (100..2148u32).collect();
    while streamed.is_none() {
        let mut budget = 1024u64;
        streamed = upload.advance(device, BufferKind::Storage, &chunk_source, &mut budget)?;
    }
    let streamed = streamed.ok_or(RhiError::Driver("missing streamed buffer"))?;
    while !device.uploads_ready()? {
        std::thread::yield_now();
    }
    assert_eq!(device.queue().read_buffer(&streamed)?, chunk_source);

    let pipeline = device.create_compute_pipeline(Shader::new(INCREMENT_WGSL, "inc"))?;
    let mut encoder = device.create_encoder();
    encoder.dispatch(&pipeline, &storage, [64, 1, 1])?;
    device.queue().submit(encoder)?;
    let out = device.queue().read_buffer(&storage)?;
    assert_eq!(out.len(), input.len());
    for (i, &v) in out.iter().enumerate() {
        assert_eq!(v, i as u32 + 7);
    }

    let stats = device.rebar_stats();
    if let Some(expected) = expect_rebar {
        assert_eq!(stats.mode, expected);
        if expected != RebarUploadMode::StagingCopy {
            assert!(stats.ring_bytes > 0);
            assert!(stats.uploaded_bytes > 0);
            assert!(stats.uploads > 0);
        }
    }

    drop((pipeline, streamed, indirect, indices, storage));
    let after = device.memory_report().unwrap_or_default();
    assert_eq!(
        after.tracked_device, baseline.tracked_device,
        "device-local VRAM tally must return to baseline after releasing buffers"
    );
    if expect_rebar.is_some_and(|m| m != RebarUploadMode::StagingCopy) {
        assert_eq!(
            after.tracked_host, baseline.tracked_host,
            "ReBAR / GPU_UPLOAD linear buffer path must not allocate host staging buffers"
        );
    }
    Ok(())
}

#[test]
fn offline_shader_bundle_verifies_digests_and_rejects_corruption() -> TestResult {
    let dir = tempfile::tempdir()?;
    let specs = shader::static_shaders();
    let summary = bake_all(dir.path(), &specs, None, true)?;
    assert_eq!(summary.shaders, specs.len());
    assert_eq!(summary.spv_count, specs.len());
    assert_eq!(verify_bundle(dir.path())?, specs.len());

    // Tamper with one manifest-verified .spv file and confirm rejection.
    let target = dir.path().join("rhi_fullscreen_vs.spv");
    let mut bytes = std::fs::read(&target)?;
    bytes[0] ^= 0xFF;
    std::fs::write(&target, &bytes)?;
    assert!(verify_bundle(dir.path()).is_err());
    Ok(())
}

#[test]
fn simulated_profiles_enforce_rebar_fallback_and_vram_budget_deduction() -> TestResult {
    let rx580 = HardwareCapabilities::simulated("rx580_4g").ok_or("missing rx580_4g")?;
    assert_eq!(
        rx580.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, false),
        (RebarUploadMode::StagingCopy, 0)
    );
    assert_eq!(
        rx580.resolve_rebar(FeatureLevel::Vulkan13, RebarMode::On, false),
        (RebarUploadMode::StagingCopy, 0)
    );

    let mut rtx3070 = HardwareCapabilities::simulated("rtx3070_8g").ok_or("missing rtx3070_8g")?;
    let full_pool = rtx3070.pool();
    let (mode, ring) = rtx3070.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, false);
    assert_eq!(mode, RebarUploadMode::Dx12GpuUpload);
    assert_eq!(ring, HardwareCapabilities::REBAR_RING_BYTES_SMALL);
    rtx3070.rebar_ring_bytes = ring;
    assert_eq!(rtx3070.pool(), full_pool - ring);

    let mut rtx5070ti =
        HardwareCapabilities::simulated("rtx5070ti_16g").ok_or("missing rtx5070ti_16g")?;
    let full_16g_pool = rtx5070ti.pool();
    let (vk_mode, vk_ring) =
        rtx5070ti.resolve_rebar(FeatureLevel::Vulkan13, RebarMode::Auto, false);
    assert_eq!(vk_mode, RebarUploadMode::VulkanRebar);
    assert_eq!(vk_ring, HardwareCapabilities::REBAR_RING_BYTES_LARGE);
    rtx5070ti.rebar_ring_bytes = vk_ring;
    assert_eq!(rtx5070ti.pool(), full_16g_pool - vk_ring);
    Ok(())
}

#[cfg(windows)]
#[test]
fn dx12_pso_cache_hits_self_heals_and_rebar_uploads_cleanly() -> TestResult {
    let _lock = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let _guard = CacheGuard::set(CacheConfig {
        root: Some(dir.path().to_path_buf()),
        enabled: true,
        shader_from_source: false,
        rebar: RebarMode::Auto,
        shader_bin_dir: None,
        max_mib: 512,
    });

    // Cold device: compile pipeline, flush PSO library to disk, and test ReBAR / fallback path.
    let device_a = openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?;
    let expected_mode = if device_a.adapter_info().hardware.rebar_ring_bytes > 0 {
        Some(RebarUploadMode::Dx12GpuUpload)
    } else {
        Some(RebarUploadMode::StagingCopy)
    };
    verify_linear_roundtrip(&device_a, expected_mode)?;
    device_a.flush_pipeline_cache();
    let cold = device_a.pipeline_cache_stats();
    assert!(cold.pso_misses >= 1, "expected cold PSO miss, got {cold:?}");
    drop(device_a);

    // Warm device: identical shader should hit the persisted DX12 pipeline library.
    let device_b = openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_b, expected_mode)?;
    let warm = device_b.pipeline_cache_stats();
    assert!(
        warm.pso_hits >= 1,
        "expected warm DX12 PSO hit from persisted library, got {warm:?}"
    );
    drop(device_b);

    // Corrupt every PSO file on disk and confirm self-healing fallback.
    let pso_dir = dir.path().join("pso");
    for entry in std::fs::read_dir(&pso_dir)?.flatten() {
        if entry.path().is_file() {
            std::fs::write(entry.path(), b"MBVEPSO1corrupted_blob")?;
        }
    }
    let device_c = openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_c, expected_mode)?;
    let healed = device_c.pipeline_cache_stats();
    assert!(
        healed.pso_invalidations >= 1,
        "expected corrupt DX12 PSO cache to record invalidation, got {healed:?}"
    );
    drop(device_c);

    // Explicit --rebar off must force StagingCopy cleanly.
    cache::update(|c| c.rebar = RebarMode::Off);
    let device_off = openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_off, Some(RebarUploadMode::StagingCopy))?;
    Ok(())
}

#[test]
fn vulkan_pso_cache_hits_self_heals_and_rebar_uploads_cleanly() -> TestResult {
    let _lock = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir()?;
    let _guard = CacheGuard::set(CacheConfig {
        root: Some(dir.path().to_path_buf()),
        enabled: true,
        shader_from_source: false,
        rebar: RebarMode::Auto,
        shader_bin_dir: None,
        max_mib: 512,
    });

    let Ok(device_a) = openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto) else {
        return Ok(());
    };
    let expected_mode = if device_a.adapter_info().hardware.rebar_ring_bytes > 0 {
        Some(RebarUploadMode::VulkanRebar)
    } else {
        Some(RebarUploadMode::StagingCopy)
    };
    verify_linear_roundtrip(&device_a, expected_mode)?;
    device_a.flush_pipeline_cache();
    let cold = device_a.pipeline_cache_stats();
    assert!(
        cold.pso_misses >= 1,
        "expected cold Vulkan PSO miss, got {cold:?}"
    );
    drop(device_a);

    let device_b = openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_b, expected_mode)?;
    let warm = device_b.pipeline_cache_stats();
    assert!(
        warm.pso_hits >= 1,
        "expected warm Vulkan PSO hit from persisted cache, got {warm:?}"
    );
    drop(device_b);

    // Corrupt persisted VkPipelineCache file and confirm self-healing fallback.
    let pso_dir = dir.path().join("pso");
    for entry in std::fs::read_dir(&pso_dir)?.flatten() {
        if entry.path().is_file() {
            std::fs::write(entry.path(), b"MBVEPSO1bad_vk_blob")?;
        }
    }
    let device_c = openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_c, expected_mode)?;
    let healed = device_c.pipeline_cache_stats();
    assert!(
        healed.pso_invalidations >= 1,
        "expected corrupt Vulkan PSO cache to self-heal, got {healed:?}"
    );
    drop(device_c);

    cache::update(|c| c.rebar = RebarMode::Off);
    let device_off = openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto)?;
    verify_linear_roundtrip(&device_off, Some(RebarUploadMode::StagingCopy))?;
    Ok(())
}
