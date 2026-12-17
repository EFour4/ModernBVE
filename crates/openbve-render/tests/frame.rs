//! Headless scene tests. The input is in metres at a 150 km world offset.
#![forbid(unsafe_code)]
use anyhow::Result;
use glam::{DVec3, Mat4, Vec2};
use openbve_formats::{MeshVertex, RawImageRgba8, StaticMesh32, TransparencyClass};
use openbve_math::{
    CubicSpline, DepthMode, Orientation64, Radians64, TrackDistance, WorldPos64, perspective_lh,
};
use openbve_render::{geometry::*, texture::*, *};
use openbve_rhi::{AdapterPreference, Device, Queue, RhiError};

fn pose(x: f64, z: f64) -> Pose {
    Pose {
        position: WorldPos64(DVec3::new(150000.0 + x, 0., 150000.0 + z)),
        orientation: Orientation64::IDENTITY,
    }
}
fn scene<D: Device>(device: D) -> Result<()> {
    let mut meshes = MeshAtlas::default();
    let batches = meshes.insert(&StaticMesh32 {
        vertices: [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]]
            .map(|[x, y]| MeshVertex {
                position: DVec3::new(x, y, 0.),
                ..Default::default()
            })
            .to_vec(),
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    })?;
    // Two-pixel printed stroke on a flat sign at native resolution.
    let stroke = meshes.insert(&StaticMesh32 {
        vertices: [
            [-0.0625, -0.8],
            [0.0625, -0.8],
            [0.0625, 0.8],
            [-0.0625, 0.8],
        ]
        .map(|[x, y]| MeshVertex {
            position: DVec3::new(x, y, 0.),
            ..Default::default()
        })
        .to_vec(),
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    })?;
    // TML tunnel objects include quads welded down to a single point.
    // Use non-binary fractions so fused edge products can leave residues.
    let collapsed = meshes.insert(&StaticMesh32 {
        vertices: vec![
            MeshVertex {
                position: DVec3::new(0.137, -0.219, 0.),
                ..Default::default()
            };
            4
        ],
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    })?;
    let atlas = meshes.upload(&device)?;
    let meshlet = &batches[0].lods[0].meshlets[0];
    let camera = Camera {
        eye: pose(0., 0.),
        projection: Mat4::IDENTITY,
        extent: [32, 32],
    };
    let mut renderer = Renderer::new(&device)?;
    let draw = |x, z, surface, color| Draw {
        meshlet,
        placement: Placement::Fixed(pose(x, z)),
        surface,
        color,
        mip: None,
        material: None,
    };
    let red = draw(0., 0.8, Surface::Opaque, [255, 0, 0, 255]);
    let blue = draw(0., 0.4, Surface::Opaque, [0, 0, 255, 255]);
    // The two triangles cross more than 64 tiles each. Verify every
    // interior pixel, including the shared edge and partial workgroups.
    let large = Camera {
        extent: [193, 181],
        ..camera
    };
    for draws in [&[blue, red][..], &[blue][..]] {
        let f = renderer.render(&device, large, &atlas, draws, &[], &[])?;
        let words = device.queue().read_buffer(&f.buffer)?;
        let base = words[0] as usize;
        assert!(words[base + 26] + words[base + 27] >= 2);
        let image = f.read(&device)?;
        let expected = if draws.len() == 2 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        for y in 21..160 {
            assert!(
                image.current[y * 193 + 22..y * 193 + 171]
                    .iter()
                    .all(|&pixel| pixel == expected)
            );
        }
        assert_eq!(image.current[0], [0; 4]);
    }
    renderer.reset();
    let p = 16 * 32 + 16;
    let point = Draw {
        meshlet: &collapsed[0].lods[0].meshlets[0],
        ..red
    };
    let empty = renderer.render(&device, camera, &atlas, &[point], &[], &[])?;
    let words = device.queue().read_buffer(&empty.buffer)?;
    let base = words[0] as usize;
    let bins = words[base + 3] as usize;
    assert!((0..words[base + 15] as usize).all(|i| words[bins + 130 * i] == 0));
    assert!(empty.read(&device)?.current.iter().all(|&p| p == [0; 4]));
    renderer.reset();
    // BaseRenderer.cs 2153-2155 subtracts the eye in double precision.
    // Depth ties replace (Lequal in GL, GreaterEqual here).
    let render = |r: &mut Renderer<D>, draws: &[Draw<'_>]| -> Result<Readback> {
        r.render(&device, camera, &atlas, draws, &[], &[])?
            .read(&device)
            .map_err(Into::into)
    };
    // World-space geometry stays aligned to the pixel grid for all 16
    // jitter phases. History cannot spread a stroke into its neighbours.
    renderer.set_coverage_samples(1)?;
    let line = Draw {
        meshlet: &stroke[0].lods[0].meshlets[0],
        ..red
    };
    let paper = draw(0., 0.8, Surface::Opaque, [0, 0, 255, 255]);
    for _ in 0..16 {
        let frame = render(&mut renderer, &[paper, line])?;
        assert_eq!(frame.current[p], red.color);
        assert_eq!(frame.current[p + 1], paper.color);
        assert_eq!(frame.rgba[p], red.color);
        assert_eq!(frame.rgba[p + 1], paper.color);
    }
    renderer.set_coverage_samples(4)?;
    renderer.reset();
    let frame = render(&mut renderer, &[blue, red])?;
    assert_eq!(frame.rgba[p], [255, 0, 0, 255]);
    assert_eq!(frame.depth[p], 0.8);
    assert_eq!(frame.rgba[0], [0; 4]);
    let green = draw(0., 0.8, Surface::Opaque, [0, 255, 0, 255]);
    assert_eq!(
        render(&mut renderer, &[red, green])?.rgba[p],
        [0, 255, 0, 255]
    );
    // Removing the foreground must reveal the previously occluded mesh.
    assert_eq!(render(&mut renderer, &[blue])?.rgba[p], [0, 0, 255, 255]);
    // A moving object travels exactly two pixels after subtracting jitter.
    let moving = Draw {
        placement: Placement::Moving {
            current: pose(0.125, 0.4),
            previous: pose(0., 0.4),
        },
        ..blue
    };
    let frame = render(&mut renderer, &[moving])?;
    assert!(
        frame.motion[p].abs_diff_eq(Vec2::new(-2., 0.), 1e-4),
        "{:?}",
        frame.motion[p]
    );
    renderer.reset();
    // LibRender2/BaseRenderer.cs 1325-1337 removes the hard clip when A2C
    // is active. Exactly half opacity should write two of four samples.
    let half = draw(0., 0.6, Surface::Cutout, [255, 255, 255, 128]);
    let frame = render(&mut renderer, &[half])?;
    assert!((127..=128).contains(&frame.rgba[p][0]));
    assert_eq!(frame.depth[p], 0.0);
    // Screen.cs passes the selected sample count to GraphicsMode. Check
    // quantized coverage before TAA so history cannot hide a stale count.
    let cutout = draw(0., 0.6, Surface::Cutout, [255, 255, 255, 100]);
    for (samples, expected) in [(1, 0), (2, 128), (4, 128), (8, 96)] {
        renderer.set_coverage_samples(samples)?;
        let frame = render(&mut renderer, &[cutout])?;
        assert!(
            frame.current[p][0].abs_diff(expected) <= 1,
            "{samples}x: {:?}",
            frame.current[p]
        );
    }
    assert!(renderer.set_coverage_samples(3).is_err());
    renderer.set_coverage_samples(4)?;
    // OpenBVE/Graphics/NewRenderer.cs 234-249. Blended faces test depth
    // but never occlude geometry. WBOIT revealage = (1 - alpha)^2.
    let a = draw(0., 0.8, Surface::Glass, [255, 0, 0, 128]);
    let b = draw(0., 0.6, Surface::Glass, [0, 255, 0, 128]);
    renderer.reset();
    let glass = render(&mut renderer, &[a, b])?;
    renderer.reset();
    assert_eq!(glass.rgba, render(&mut renderer, &[b, a])?.rgba);
    assert_eq!(glass.depth[p], 0.);
    let [r, g, _, alpha] = glass.rgba[p];
    assert!(r > g && g > 0 && alpha == 192, "{:?}", glass.rgba[p]);
    renderer.reset();
    assert_eq!(render(&mut renderer, &[red, b])?.rgba[p], [255, 0, 0, 255]);
    let chain = transcode(
        TextureId(1),
        RawImageRgba8 {
            width: 1,
            height: 1,
            rgba: vec![0, 255, 0, 255],
            transparency: TransparencyClass::Opaque,
        },
        Compression::Bc7,
    )?;
    let mut cache = MipCache::new(&device, 256);
    cache.upload(&chain[0])?;
    let mip = cache
        .get(chain[0].key())
        .ok_or_else(|| anyhow::anyhow!("mip missing"))?;
    renderer.reset();
    let textured = Draw {
        mip: Some(0),
        color: [255; 4],
        ..red
    };
    let frame = renderer
        .render(&device, camera, &atlas, &[textured], &[], &[mip])?
        .read(&device)?;
    assert!(frame.rgba[p][1] >= 254 && frame.rgba[p][0] <= 1);
    // A closer quad fully covers the viewport. The blue quad is deferred
    // on frame two, then rescued by the late pass when the cover disappears.
    let perspective = Camera {
        projection: perspective_lh(
            Radians64(std::f64::consts::FRAC_PI_2),
            1.,
            0.1,
            100.,
            DepthMode::ReverseZ,
        )?,
        ..camera
    };
    let cover = Draw {
        placement: Placement::Fixed(pose(0., 0.5)),
        ..red
    };
    let far = Draw {
        placement: Placement::Fixed(pose(0., 4.)),
        ..blue
    };
    renderer.reset();
    for (scene, counts, expected) in [
        (&[far, cover][..], [1, 0], red.color),
        (&[far, cover][..], [0, 0], red.color),
        (&[far][..], [0, 1], blue.color),
    ] {
        let frame = renderer.render(&device, perspective, &atlas, scene, &[], &[])?;
        let words = device.queue().read_buffer(&frame.buffer)?;
        // Visibility header words 6 and 7 locate the two indirect arrays.
        assert_eq!([6, 7].map(|phase| words[words[phase] as usize + 1]), counts);
        assert_eq!(words[frame.color as usize + p].to_le_bytes(), expected);
    }
    // At 1x, reuse the early depth winner even when the tile spills.
    // The previous cover hides the blue draw, but the early red draws
    // moved back, revealing it. An early glass pane remains in front.
    renderer.set_coverage_samples(1)?;
    let hidden = renderer.render(&device, perspective, &atlas, &[cover], &[], &[])?;
    assert!(hidden.temporal_reset());
    assert_eq!(hidden.output, hidden.color);
    let early = Draw {
        placement: Placement::Moving {
            previous: pose(0., 0.5),
            current: pose(0., 4.),
        },
        ..red
    };
    let pane = Draw {
        placement: Placement::Moving {
            previous: pose(0., 0.5),
            current: pose(0., 1.),
        },
        ..b
    };
    let mut revealed = vec![early; 130];
    revealed.push(pane);
    revealed.push(Draw {
        placement: Placement::Fixed(pose(0., 2.)),
        ..blue
    });
    let frame = renderer.render(&device, perspective, &atlas, &revealed, &[], &[])?;
    assert!(!frame.temporal_reset());
    let words = device.queue().read_buffer(&frame.buffer)?;
    assert_eq!(words[words[6] as usize + 131 * 5 + 1], 0);
    assert_eq!(words[words[7] as usize + 131 * 5 + 1], 1);
    let (raw, nearest, _) = frame.temporal_input();
    let [r, g, b, a] = words[raw as usize + p].to_le_bytes();
    assert_eq!([r, a], [0, 255]);
    assert!(g.abs_diff(128) <= 1 && b.abs_diff(127) <= 1);
    assert!(
        f32::from_bits(words[nearest as usize + p])
            > f32::from_bits(words[frame.depth as usize + p])
    );
    // A single tile can spill 1024 keys. After exhausting it, the
    // unbinned fallback must still reject collapsed faces and break ties
    // in input order, without replaying a partial early visibility list.
    let mut crowded = vec![red; 600];
    crowded.extend([green, point]);
    let tiny = Camera {
        extent: [1, 1],
        ..camera
    };
    let frame = renderer.render(&device, tiny, &atlas, &crowded, &[], &[])?;
    let words = device.queue().read_buffer(&frame.buffer)?;
    let tiles = words[words[0] as usize + 3] as usize;
    assert_ne!(words[tiles] & 0x8000_0000, 0);
    assert_eq!(words[frame.color as usize].to_le_bytes(), green.color);
    renderer.set_coverage_samples(4)?;
    // Exceed the 128-triangle tile budget. Replacement at equal depth
    // must still select the last input, regardless of atomic bin order.
    renderer.reset();
    let mut dense = vec![red; 65];
    dense.push(green);
    assert_eq!(render(&mut renderer, &dense)?.rgba[p], [0, 255, 0, 255]);
    assert_eq!(render(&mut renderer, &[])?.rgba[p], [0; 4]);
    assert!(
        renderer
            .render(&device, camera, &atlas, &[textured], &[], &[])
            .is_err()
    );
    wire(&device, &mut renderer, camera)?;
    Ok(())
}

fn wire<D: Device>(device: &D, renderer: &mut Renderer<D>, camera: Camera) -> Result<()> {
    let mut meshes = MeshAtlas::default();
    // A 0.7-pixel wire split across two horizontal spline instances.
    let batches = meshes.insert(&StaticMesh32 {
        vertices: [[0., -0.35], [0., 0.35], [0.875, 0.35], [0.875, -0.35]]
            .map(|[z, y]| MeshVertex {
                position: DVec3::new(0., y / 16., z),
                ..Default::default()
            })
            .to_vec(),
        indices: vec![0, 1, 2, 2, 3, 0],
        ..Default::default()
    })?;
    let atlas = meshes.upload(device)?;
    let runs = [SplineRun {
        path: CubicSpline {
            start: pose(-0.875, 0.7).position,
            end: pose(0.875, 0.7).position,
            start_tangent: DVec3::X,
            end_tangent: DVec3::X,
            span: TrackDistance(1.75),
        },
        kind: RepeatKind::Catenary,
        offset: Vec2::new(0., -0.36 / 16.),
        first: TrackDistance(0.),
        spacing: TrackDistance(0.875),
        count: 2,
    }];
    let draws = [0, 1].map(|id| Draw {
        meshlet: &batches[0].lods[0].meshlets[0],
        placement: Placement::Spline(id),
        surface: Surface::Opaque,
        color: [255; 4],
        mip: None,
        material: None,
    });
    renderer.reset();
    let p = 16 * 32 + 12;
    let mut previous = 0i32;
    let mut previous_raw = 0i32;
    let mut variation = 0;
    let mut raw_variation = 0;
    for phase in 0..16 {
        let f = renderer
            .render(device, camera, &atlas, &draws, &runs, &[])?
            .read(device)?;
        assert!(f.motion[p].length() < 1e-4);
        assert!(f.current[p][0] > 0 && f.current[p + 8][0] > 0);
        let value = i32::from(f.rgba[p][0]);
        let raw = i32::from(f.current[p][0]);
        if phase == 0 {
            assert_eq!(raw, value);
        } else {
            variation += (value - previous).abs();
            raw_variation += (raw - previous_raw).abs();
        }
        previous = value;
        previous_raw = raw;
    }
    assert!(
        variation < raw_variation,
        "wire variation {variation} vs {raw_variation}"
    );
    let moved = Camera {
        eye: pose(0.125, 0.),
        ..camera
    };
    let f = renderer
        .render(device, moved, &atlas, &draws, &runs, &[])?
        .read(device)?;
    assert!(
        f.motion[p].abs_diff_eq(Vec2::new(2., 0.), 1e-4),
        "{:?}",
        f.motion[p]
    );
    let resized = Camera {
        extent: [31, 33],
        ..moved
    };
    let f = renderer
        .render(device, resized, &atlas, &draws, &runs, &[])?
        .read(device)?;
    assert_eq!(f.rgba, f.current);
    Ok(())
}

#[cfg(windows)]
#[test]
fn dx11_frame() -> Result<()> {
    scene(openbve_rhi::dx11::Dx11Device::new(AdapterPreference::Warp)?)
}
#[cfg(windows)]
#[test]
fn dx12_frame() -> Result<()> {
    scene(openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?)
}
#[test]
fn vulkan_frame() -> Result<()> {
    match openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Ok(device) => scene(device),
        Err(RhiError::Unavailable(_)) => Ok(()),
        Err(e) => Err(e.into()),
    }
}
