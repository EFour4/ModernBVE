//! Golden buffers use a two-sided receiver 150 km from the origin. Place
//! the blocker behind the eye so visible-only ray or shadow lists fail.
#![forbid(unsafe_code)]
use anyhow::Result;
use glam::{DVec3, Vec3};
use openbve_formats::{MeshVertex, StaticMesh32};
use openbve_math::{DepthMode, Orientation64, WorldPos64, orthographic_lh};
use openbve_render::{geometry::*, lighting::*, *};
use openbve_rhi::{AccelerationDevice, AdapterPreference, Queue, RayTracingTier, RhiError};

fn pose(x: f64, z: f64) -> Pose {
    Pose {
        position: WorldPos64(DVec3::new(150000. + x, 0., 150000. + z)),
        orientation: Orientation64::IDENTITY,
    }
}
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
fn history(words: &[u32], i: usize) -> &[u32] {
    let header = words[words[0] as usize + 16] as usize;
    let start = words[header + 13] as usize + 8 * i;
    &words[start..start + 8]
}

fn validate<D: AccelerationDevice>(device: &D) -> Result<()> {
    let mut atlas = MeshAtlas::default();
    let wall = atlas.insert(&quad(2.))?;
    let panel = atlas.insert(&quad(0.35))?;
    let wire = atlas.insert(&quad(0.005))?;
    let mut tilted = quad(2.);
    for v in &mut tilted.vertices {
        v.normal = DVec3::new(0.6, 0., -0.8);
    }
    let tilted = atlas.insert(&tilted)?;
    fn mesh(batch: &[Batch]) -> &Meshlet {
        &batch[0].lods[0].meshlets[0]
    }
    let wall = mesh(&wall);
    let panel = mesh(&panel);
    let wire = mesh(&wire);
    let camera = Camera {
        eye: pose(0., 0.),
        projection: orthographic_lh(-1., 1., -1., 1., 0., 4., DepthMode::ReverseZ)?,
        extent: [64, 64],
    };
    let surface = Draw {
        meshlet: wall,
        placement: Placement::Fixed(pose(0., 1.5)),
        surface: Surface::Opaque,
        color: [200, 160, 120, 255],
        mip: None,
        material: None,
    };
    let door = Draw {
        meshlet: panel,
        placement: Placement::Moving {
            current: pose(0., -0.5),
            previous: pose(0., -0.5),
        },
        color: [0, 0, 0, 255],
        ..surface
    };
    let mut page = RoutePage::upload(device, &atlas)?;
    let mut golden = None;
    let center = 32 * 64 + 32;
    let rt = device.capabilities().ray_tracing == RayTracingTier::InlineRayQuery;
    for mode in [RtMode::Off, RtMode::On] {
        let mut renderer = LitRenderer::new(device, mode)?;
        renderer.set_shadow_resolution(256)?;
        renderer.prewarm(device, &mut page, &[wall, wall])?;
        let inline = rt && mode == RtMode::On;
        assert_eq!(renderer.path() == LightingPath::Inline, inline);
        assert_eq!(page.resident_blas(), usize::from(inline));
        let render = |renderer: &mut LitRenderer<D>,
                      page: &mut RoutePage<'_, D>,
                      draws: &[Draw<'_>],
                      roughness: &[f32],
                      probes: &[IrradianceProbe]|
         -> Result<_> {
            let frame = renderer.render(
                device,
                camera,
                page,
                Scene {
                    draws,
                    runs: &[],
                    mips: &[],
                    roughness,
                    sun: Vec3::NEG_Z,
                    probes,
                },
            )?;
            Ok((
                frame.read(device)?,
                device.queue().read_buffer(&frame.buffer)?,
            ))
        };
        let (empty, _) = render(&mut renderer, &mut page, &[], &[], &[])?;
        assert!(empty.rgba.iter().all(|&c| c == [0; 4]));
        renderer.reset();
        let (lit, _) = render(&mut renderer, &mut page, &[surface], &[], &[])?;
        assert!(
            lit.rgba.iter().all(|&c| c == surface.color),
            "{:?}",
            lit.rgba[center]
        );
        renderer.reset();
        let (shadow, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_eq!(shadow.rgba[center], [50, 40, 30, 255]);
        assert_eq!(shadow.rgba[center + 24], surface.color);
        assert_eq!(shadow.depth, lit.depth);
        // Interior strips exclude PCF and soft silhouette transition pixels.
        let strips: Vec<_> = shadow
            .rgba
            .as_chunks::<64>()
            .0
            .iter()
            .flat_map(|row| [row[5], row[32], row[58]])
            .collect();
        if let Some(reference) = &golden {
            assert_eq!(&strips, reference);
        } else {
            golden = Some(strips);
        }
        let opened = Draw {
            placement: Placement::Moving {
                current: pose(1., -0.5),
                previous: pose(0., -0.5),
            },
            ..door
        };
        let (changed, words) = render(&mut renderer, &mut page, &[surface, opened], &[], &[])?;
        assert_eq!(changed.current[center], surface.color);
        if inline {
            let samples = |i: usize| f32::from_bits(history(&words, i)[3]);
            assert_eq!(samples(center), 1.); // central visibility changed
            assert_eq!(samples(center - 24), 2.);
            // Motion of a visible door carries the history to a different
            // pixel. Newly uncovered background must reject its old depth.
            let sliding = |x, old| Draw {
                meshlet: panel,
                placement: Placement::Moving {
                    current: pose(x, 0.75),
                    previous: pose(old, 0.75),
                },
                ..surface
            };
            renderer.reset();
            render(
                &mut renderer,
                &mut page,
                &[surface, sliding(-0.5, -0.5)],
                &[],
                &[],
            )?;
            let (moving, words) = render(
                &mut renderer,
                &mut page,
                &[surface, sliding(0., -0.5)],
                &[],
                &[],
            )?;
            assert!((moving.motion[center].x + 16.).abs() < 0.001);
            assert_eq!(f32::from_bits(history(&words, center)[3]), 2.);
            assert_eq!(f32::from_bits(history(&words, center - 16)[3]), 1.);
            let slanted = Draw {
                meshlet: mesh(&tilted),
                ..surface
            };
            let (_, words) = render(&mut renderer, &mut page, &[slanted], &[], &[])?;
            assert_eq!(f32::from_bits(history(&words, center + 24)[3]), 1.);
            // Last coverage lane resolves at x=32+5/8 in the first phase.
            let cable = Draw {
                meshlet: wire,
                placement: Placement::Fixed(pose(0.01953125, -0.05)),
                ..door
            };
            renderer.reset();
            let (thin, _) = render(&mut renderer, &mut page, &[surface, cable], &[], &[])?;
            assert!(thin.current[center][0] <= 126, "{:?}", thin.current[center]);
            assert!(thin.current[center + 1][0] >= 195);
            // At the same receiver 9 mm beyond a shadow edge the solar
            // disk clears a close blocker and intersects a distant one.
            let mut penumbra = |z| -> Result<usize> {
                let blocker = Draw {
                    placement: Placement::Fixed(pose(0.01953125 - 0.35 - 0.009, z)),
                    ..door
                };
                renderer.reset();
                let (_, words) = render(&mut renderer, &mut page, &[surface, blocker], &[], &[])?;
                let header = words[words[0] as usize + 16] as usize;
                let first = words[header + 17] as usize;
                Ok((0..64)
                    .filter(|y| words[first + 32 * (y * 64 + 32) + 8] != u32::MAX)
                    .count())
            };
            assert_eq!(penumbra(-0.05)?, 0);
            assert!((5..50).contains(&penumbra(-4.)?));
            let red = Draw {
                meshlet: wall,
                color: [255, 0, 0, 255],
                placement: Placement::Fixed(pose(0., -0.1)),
                ..door
            };
            renderer.reset();
            let (matte, noisy) = render(&mut renderer, &mut page, &[surface, red], &[], &[])?;
            // Compare spatial variation against unfiltered first-frame GI.
            let variation = |sample: &dyn Fn(usize) -> f32| {
                (0..4095)
                    .filter(|i| i % 64 != 63)
                    .map(|i| (sample(i) - sample(i + 1)).abs())
                    .sum::<f32>()
            };
            let before = variation(&|i| 255. * f32::from_bits(history(&noisy, i)[0]));
            let after = variation(&|i| f32::from(matte.current[i][0]));
            assert!(after < before * 0.7, "variation {before} -> {after}");
            renderer.reset();
            let (gloss, _) = render(&mut renderer, &mut page, &[surface, red], &[0., 1.], &[])?;
            let rgb_sum = |image: &Readback, channel: usize| {
                image
                    .current
                    .iter()
                    .map(|c| u32::from(c[channel]))
                    .sum::<u32>()
            };
            // The wall faces away from the sun. Red bleed is from diffuse GI.
            assert!(rgb_sum(&matte, 0) > 50 * 4096);
            assert!(rgb_sum(&matte, 1) < 40 * 4096);
            assert!(rgb_sum(&gloss, 0) > rgb_sum(&matte, 0) + 1000);
        } else {
            let probe = IrradianceProbe {
                center: pose(0., 1.5).position,
                radius: 0.5,
                irradiance: Vec3::new(0., 0.5, 0.),
            };
            renderer.reset();
            let (bounce, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[probe])?;
            assert!(bounce.current[center][1] > 115);
            assert_eq!(bounce.current[center + 24], surface.color);
        }
        // Atmosphere.cs:14–17 and Colors.Color24.cs:128 use LightGrey
        // (178/255) for both terms. default.vert:110–122 clamps the sum
        // before texturing. A shadow removes only the directional term.
        renderer.set_route_lighting(Default::default());
        let (daylight, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_eq!(daylight.current[center], [140, 112, 84, 255]);
        assert_eq!(daylight.current[center + 24], surface.color);
        renderer.set_route_lighting(openbve_formats::route::Lighting {
            ambient: Some([51, 102, 153]),
            directional: Some([51, 51, 51]),
            ..Default::default()
        });
        let (colored, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_eq!(colored.current[center], [40, 64, 72, 255]);
        assert_eq!(colored.current[center + 24], [80, 96, 96, 255]);
    }
    Ok(())
}

#[test]
fn rt_policy() -> Result<()> {
    for (arg, mode) in [
        ("auto", RtMode::Auto),
        ("on", RtMode::On),
        ("off", RtMode::Off),
    ] {
        assert_eq!(arg.parse::<RtMode>()?, mode);
        assert_eq!(
            mode.select(RayTracingTier::Unsupported),
            LightingPath::Raster
        );
        assert_eq!(
            mode.select(RayTracingTier::InlineRayQuery) == LightingPath::Inline,
            mode != RtMode::Off
        );
    }
    assert!("yes".parse::<RtMode>().is_err());
    Ok(())
}

#[cfg(windows)]
#[test]
fn dx11_golden() -> Result<()> {
    validate(&openbve_rhi::dx11::Dx11Device::new(
        AdapterPreference::Warp,
    )?)
}
#[cfg(windows)]
#[test]
fn dx12_golden() -> Result<()> {
    let device = openbve_rhi::dx12::Dx12Device::new_with_validation(AdapterPreference::Auto)?;
    eprintln!("D3D12 validation enabled: {}", device.validation_enabled());
    validate(&device)
}
#[test]
fn vulkan_golden() -> Result<()> {
    match openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(reason)) => {
            eprintln!("Skipping Vulkan: {reason}");
            Ok(())
        }
        other => validate(&other?),
    }
}
