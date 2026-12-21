//! A retired route page must hand every BLAS and atlas buffer back to the
//! allocator. Leaked page memory stacks up across swaps until the adapter
//! is oversubscribed and every pass runs from system memory.
#![forbid(unsafe_code)]
#![cfg(windows)]
use anyhow::Result;
use glam::{DVec3, Vec3};
use openbve_formats::{MeshVertex, StaticMesh32};
use openbve_math::{DepthMode, Orientation64, WorldPos64, orthographic_lh};
use openbve_render::{geometry::*, lighting::*, *};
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

#[test]
fn camera_reset_reuses_ping_pong_storage_across_cab_and_exterior() -> Result<()> {
    let device = Dx12Device::new(AdapterPreference::Auto)?;
    let mut renderer = LitRenderer::new(&device, RtMode::Off)?;
    renderer.set_shadow_resolution(64)?;
    renderer.set_vendor_output(Some([128, 128]));
    let mut atlas = MeshAtlas::default();
    let batch = atlas.insert(&quad(1.))?;
    let meshlet = &batch[0].lods[0].meshlets[0];
    let mut page = RoutePage::upload_owned(&device, atlas)?;
    let pose = Pose {
        position: WorldPos64(DVec3::ZERO),
        orientation: Orientation64::IDENTITY,
    };
    let camera = Camera {
        eye: pose,
        projection: orthographic_lh(-1., 1., -1., 1., 0., 4., DepthMode::ReverseZ)?,
        extent: [64, 64],
    };
    let draw = Draw {
        meshlet,
        placement: Placement::Fixed(Pose {
            position: WorldPos64(DVec3::new(0., 0., 1.5)),
            orientation: Orientation64::IDENTITY,
        }),
        surface: Surface::Opaque,
        color: [200, 160, 120, 255],
        mip: None,
        material: None,
    };
    let render_view = |renderer: &mut LitRenderer<Dx12Device>,
                       page: &mut RoutePage<'_, Dx12Device>,
                       cab_start: usize|
     -> Result<bool> {
        renderer.set_environment(Environment {
            background: 0..0,
            cab_start,
            headlamp: pose,
            wetness: 0.,
            darkness: 0.,
            seconds: 1.,
        });
        renderer.set_presentation_metadata(vec![0; 16]);
        let frame = renderer.render(
            &device,
            camera,
            page,
            Scene {
                draws: &[draw],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: Vec3::NEG_Z,
                probes: &[],
            },
        )?;
        Ok(frame.temporal_reset())
    };
    // Prime both exterior ping-pong buffers (cab_start == draws.len()).
    assert!(render_view(&mut renderer, &mut page, 1)?);
    assert!(!render_view(&mut renderer, &mut page, 1)?);
    let steady = tracked(&device)?;
    let steady_allocs = device
        .memory_report()
        .ok_or_else(|| anyhow::anyhow!("DX12 reports memory"))?
        .allocations;
    // Switch F2 -> F1 (enables the native cab plane) and back F1 -> F2.
    for cab_start in [0, 1, 0, 1] {
        renderer.reset();
        assert!(
            render_view(&mut renderer, &mut page, cab_start)?,
            "camera cut must still reset temporal history"
        );
        assert!(!render_view(&mut renderer, &mut page, cab_start)?);
        assert_eq!(
            tracked(&device)?,
            steady,
            "camera reset reallocated ping-pong storage"
        );
        assert_eq!(
            device
                .memory_report()
                .ok_or_else(|| anyhow::anyhow!("DX12 reports memory"))?
                .allocations,
            steady_allocs
        );
    }
    renderer.release_page();
    assert!(
        tracked(&device)? < steady,
        "release_page must still free ping-pong storage"
    );
    Ok(())
}
