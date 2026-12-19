//! A retired route page must hand every BLAS and atlas buffer back to the
//! allocator. Leaked page memory stacks up across swaps until the adapter
//! is oversubscribed and every pass runs from system memory.
#![forbid(unsafe_code)]
#![cfg(windows)]
use anyhow::Result;
use glam::DVec3;
use openbve_formats::{MeshVertex, StaticMesh32};
use openbve_render::{geometry::*, lighting::*};
use openbve_rhi::{AdapterPreference, Device, RayTracingTier, dx12::Dx12Device};

fn quad(half_width: f64) -> StaticMesh32 {
    StaticMesh32 {
        vertices: [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
            .map(|[x, y]| MeshVertex {
                position: DVec3::new(x * half_width, y * 2., 0.),
                ..Default::default()
            })
            .to_vec(),
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    }
}

fn tracked(device: &Dx12Device) -> Result<u64> {
    Ok(device
        .memory_report()
        .ok_or_else(|| anyhow::anyhow!("DX12 reports memory"))?
        .tracked_device)
}

#[test]
fn retired_page_returns_blas_and_atlas_memory() -> Result<()> {
    let device = Dx12Device::new(AdapterPreference::Auto)?;
    let rt = device.capabilities().ray_tracing == RayTracingTier::InlineRayQuery;
    let renderer = LitRenderer::new(&device, if rt { RtMode::On } else { RtMode::Off })?;
    let mut atlas = MeshAtlas::default();
    let mut batches = Vec::new();
    for i in 0..8 {
        batches.push(atlas.insert(&quad(0.5 + f64::from(i)))?);
    }
    let meshes: Vec<_> = batches.iter().map(|b| &b[0].lods[0].meshlets[0]).collect();
    let baseline = tracked(&device)?;
    for _ in 0..3 {
        let mut page = RoutePage::upload_owned(&device, atlas.clone())?;
        renderer.prewarm(&device, &mut page, &meshes)?;
        while !page.builds_ready(&device)? {
            std::thread::yield_now();
        }
        assert_eq!(page.resident_blas(), if rt { meshes.len() } else { 0 });
        assert!(tracked(&device)? > baseline, "page owns device memory");
        // The streaming path retires a bounded number per redraw.
        while !page.retire(3) {}
        assert_eq!(page.resident_blas(), 0);
        drop(page);
        assert_eq!(
            tracked(&device)?,
            baseline,
            "retired page leaked device memory"
        );
    }
    Ok(())
}
