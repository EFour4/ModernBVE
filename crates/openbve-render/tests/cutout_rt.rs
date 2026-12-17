//! Perforated shadow at 150 km. The whole blocker is behind the camera.
//! Check the central ray for every receiver pixel before denoising, then
//! check the actual rendered color in lit and occluded interiors.
#![forbid(unsafe_code)]
use anyhow::{Result, ensure};
use glam::{DVec2, DVec3, Vec3};
use openbve_formats::{Material, MeshVertex, RawImageRgba8, StaticMesh32, TransparencyClass};
use openbve_math::{DepthMode, Orientation64, WorldPos64, orthographic_lh};
use openbve_render::{geometry::MeshAtlas, lighting::*, *};
use openbve_rhi::{AccelerationDevice, AdapterPreference, Queue, RayTracingTier, RhiError};

fn bar(x: usize, y: usize) -> bool {
    x.is_multiple_of(3) || y % 4 == 3
}
fn pose(z: f64) -> Pose {
    Pose {
        position: WorldPos64(DVec3::new(150000., 0., 150000. + z)),
        orientation: Orientation64::IDENTITY,
    }
}

fn check<D: AccelerationDevice>(device: openbve_rhi::Result<D>, name: &str) -> Result<()> {
    let require = std::env::var_os("OPENBVE_GPU_VALIDATION").is_some();
    let device = match device {
        Err(RhiError::Unavailable(_)) if !require => return Ok(()),
        result => result?,
    };
    let info = device.adapter_info();
    eprintln!("{name} {info:?}");
    if device.capabilities().ray_tracing != RayTracingTier::InlineRayQuery {
        ensure!(!require, "inline ray queries required");
        return Ok(());
    }
    let mesh = StaticMesh32 {
        vertices: [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
            .map(|[x, y]| MeshVertex {
                position: DVec3::new(x, y, 0.),
                normal: DVec3::NEG_Z,
                uv: DVec2::new((x + 1.) / 2., (1. - y) / 2.),
                ..Default::default()
            })
            .to_vec(),
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    };
    let mut atlas = MeshAtlas::default();
    let batches = atlas.insert(&mesh)?;
    let meshlet = &batches[0].lods[0].meshlets[0];
    let mut page = RoutePage::upload_owned(&device, atlas)?;
    let mut renderer = LitRenderer::new(&device, RtMode::On)?;
    let mut image = RawImageRgba8 {
        width: 8,
        height: 8,
        rgba: (0..64)
            .flat_map(|i| {
                if bar(i % 8, i / 8) {
                    [0, 0, 0, 255]
                } else {
                    [255, 0, 255, 255]
                }
            })
            .collect(),
        transparency: TransparencyClass::Opaque,
    };
    image.apply_color_key([255, 0, 255])?;
    let prepared =
        std::thread::spawn(move || PreparedTextures::new(vec![image], 4096, &[ImageId(0)]))
            .join()
            .map_err(|_| anyhow::anyhow!("loader failed"))??;
    let mut upload = prepared.begin_upload();
    assert!(!upload.advance(&device, 0)?);
    let mut left = upload.remaining_bytes();
    while !upload.advance(&device, 96)? {
        let next = upload.remaining_bytes();
        assert!((1..=96).contains(&(left - next)));
        left = next;
    }
    assert_eq!(upload.remaining_bytes(), 0);
    let mut state = MaterialState::new(&Material::default(), Some(ImageId(0)), None);
    let mut keys = vec![
        BlasKey::new(meshlet, None),
        BlasKey::new(meshlet, Some(state)),
    ];
    assert!(!upload.prewarm(&device, &mut page, &mut keys, 1)?);
    assert!(upload.prewarm(&device, &mut page, &mut keys, 1)?);
    renderer.install_textures(upload)?;
    assert_eq!(page.resident_blas(), 2);
    let camera = Camera {
        eye: pose(0.),
        projection: orthographic_lh(-1., 1., -1., 1., 0., 4., DepthMode::ReverseZ)?,
        extent: [128, 128],
    };
    let wall = Draw {
        meshlet,
        placement: Placement::Fixed(pose(1.5)),
        color: [200, 160, 120, 255],
        surface: Surface::Opaque,
        mip: None,
        material: None,
    };
    let mut strip = Vec::new();
    for (step, wrap) in [(0, false), (1, true), (1, false)] {
        renderer.reset();
        state.wrap = [wrap; 2];
        state.texture_shift = [step as f32 * 0.25, -(step as f32) * 0.125];
        let fence = Draw {
            placement: Placement::Fixed(pose(-0.5)),
            color: [0, 0, 0, 255],
            material: Some(state),
            ..wall
        };
        let frame = renderer.render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &[wall, fence],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: Vec3::NEG_Z,
                probes: &[],
            },
        )?;
        let words = device.queue().read_buffer(&frame.buffer)?;
        let light = words[words[0] as usize + 16] as usize;
        let start = words[light + 17] as usize;
        let image = frame.read(&device)?;
        let sample = |i: i32| {
            if wrap {
                i.rem_euclid(8) as usize
            } else {
                i.clamp(0, 7) as usize
            }
        };
        for y in 0..128 {
            for x in 0..128 {
                let slot = y * 128 + x;
                // Coverage resolve selects a jittered sample. Map the actual
                // receiver point to the planar blocker along the axis-aligned sun.
                let g = words[light + 1] as usize + 8 * slot;
                let u = (1. + f32::from_bits(words[g])) * 4.;
                let v = (1. - f32::from_bits(words[g + 1])) * 4.;
                let blocked = bar(
                    sample(u.floor() as i32 + 2 * step),
                    sample(v.floor() as i32 - step),
                );
                assert_eq!(
                    words[start + 32 * slot],
                    if blocked { 1 } else { u32::MAX },
                    "{name} at {x},{y} step {step} wrap {wrap}"
                );
                if x % 16 == 8 && y % 16 == 8 {
                    assert_eq!(
                        image.rgba[slot],
                        if blocked {
                            [50, 40, 30, 255]
                        } else {
                            wall.color
                        }
                    );
                }
            }
        }
        strip.extend_from_slice(image.rgba.as_flattened());
    }
    if let Some(folder) = std::env::var_os("OPENBVE_RT_GOLDENS") {
        let path = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&path)?;
        image::save_buffer(
            path.join(format!("{name}-cutout.png")),
            &strip,
            128,
            384,
            image::ColorType::Rgba8,
        )?;
    }
    Ok(())
}

#[test]
fn vulkan_cutout() -> Result<()> {
    check(
        openbve_rhi::vulkan::VulkanDevice::new_with_validation(AdapterPreference::HardwareIndex(0)),
        "vulkan",
    )
}
#[cfg(windows)]
#[test]
fn dx12_cutout() -> Result<()> {
    check(
        openbve_rhi::dx12::Dx12Device::new_with_validation(AdapterPreference::HardwareIndex(0)),
        "dx12",
    )
}
