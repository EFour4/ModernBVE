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
    // Legacy carriage doors and display overlays can deliberately use
    // vertical normals on a vertical wall (default.vert:245,278).
    let mut interior = quad(2.);
    for v in &mut interior.vertices {
        v.normal = DVec3::Y;
    }
    let interior = atlas.insert(&interior)?;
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
        // A one-frame AOV must leave the displayed scene and history intact.
        renderer.set_diagnostics(Diagnostics {
            pick: Some([32, 32]),
            capture: Some(Aov::Albedo),
            ..Default::default()
        });
        let frame = renderer.render(
            device,
            camera,
            &mut page,
            Scene {
                draws: &[surface],
                runs: &[],
                mips: &[],
                roughness: &[0.625],
                sun: Vec3::NEG_Z,
                probes: &[],
            },
        )?;
        let hit = frame
            .inspect(device)?
            .ok_or_else(|| anyhow::anyhow!("missing center hit"))?;
        assert_eq!(hit.draw, 0);
        assert_eq!(hit.roughness, 0.625);
        assert!((hit.position.z - 150001.5).abs() < 0.001);
        let color = frame.capture_color(device, None)?;
        assert_eq!(
            color.get(center * 4..center * 4 + 4),
            Some(surface.color.as_slice())
        );
        renderer.set_diagnostics(Default::default());
        renderer.reset();
        // A decal just behind the visible face (or just in front of it as a
        // shadow-only overlay) is part of the same wall, never a black stripe.
        for delta in [-0.002, 0.002] {
            let decal = Draw {
                meshlet: mesh(&tilted),
                placement: Placement::Caster(pose(0., 1.5 + delta)),
                ..surface
            };
            let (image, _) = render(&mut renderer, &mut page, &[surface, decal], &[], &[])?;
            assert!(
                image.current.iter().all(|p| p[0] >= 195),
                "2 mm acne {:?} {mode:?}",
                image.current[center]
            );
            renderer.reset();
        }
        // A painted normal differs from the geometric face. A 2 mm lift
        // along the shading normal would leave a ray inside the overlay.
        let painted = Draw {
            meshlet: mesh(&tilted),
            ..surface
        };
        let overlay = Draw {
            placement: Placement::Caster(pose(0., 1.498)),
            ..surface
        };
        let (paint, words) = render(&mut renderer, &mut page, &[painted, overlay], &[], &[])?;
        if inline {
            let header = words[words[0] as usize + 16] as usize;
            let first = words[header + 17] as usize;
            assert!((0..64 * 64).all(|i| words[first + i * 6] == u32::MAX));
        } else {
            assert!(paint.current.iter().all(|p| p[0] >= 160));
        }
        renderer.reset();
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
        // Crossing a streaming boundary replaces both atlas and material
        // allocations. Reprojection must survive, even at a shadow edge.
        let mut upload = PreparedTextures::new(Vec::new(), 1 << 20, &[])?.begin_upload();
        assert!(upload.advance(device, u64::MAX)?);
        let _old = renderer.swap_textures(upload)?;
        let mut adjacent = RoutePage::upload(device, &atlas)?;
        let moving = Camera {
            eye: pose(0.002, 0.),
            ..camera
        };
        let continued = renderer.render(
            device,
            moving,
            &mut adjacent,
            Scene {
                draws: &[surface, door],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: Vec3::NEG_Z,
                probes: &[],
            },
        )?;
        assert!(!continued.temporal_reset());
        let stable = continued.read(device)?;
        assert_eq!(stable.rgba[center], shadow.rgba[center]);
        assert_eq!(stable.rgba[center + 24], shadow.rgba[center + 24]);
        renderer.reset();
        render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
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
                    .filter(|y| words[first + 6 * (y * 64 + 32) + 1] != u32::MAX)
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
            // The reflected wall is behind the camera. Its albedo is in
            // the texture alone, so a hit-ID tint or SSR cannot pass.
            renderer.set_textures(
                device,
                vec![openbve_formats::RawImageRgba8 {
                    width: 16,
                    height: 16,
                    rgba: [17, 95, 223, 255].repeat(256),
                    transparency: openbve_formats::TransparencyClass::Opaque,
                }],
            )?;
            let mirror = MaterialState::new(
                &openbve_formats::Material {
                    daytime: Some("window.png".into()),
                    ..Default::default()
                },
                None,
                None,
            );
            assert!(mirror.roughness < 0.45);
            let textured = Draw {
                color: [255; 4],
                material: Some(MaterialState::new(
                    &Default::default(),
                    Some(ImageId(0)),
                    None,
                )),
                ..red
            };
            renderer.reset();
            let (blue, reflections) = render(
                &mut renderer,
                &mut page,
                &[
                    Draw {
                        color: [160, 160, 160, 255],
                        ..surface
                    },
                    textured,
                ],
                &[mirror.roughness, 1.],
                &[],
            )?;
            let header = reflections[reflections[0] as usize + 16] as usize;
            let rays = reflections[header + 17] as usize;
            // The same texture also colours diffuse illumination away
            // from the specular highlight. A white tint loses this bleed.
            assert!(rgb_sum(&blue, 2) > rgb_sum(&blue, 0) + 1000);
            let bounce = (0..4096)
                .map(|i| reflections[rays + 6 * i + 2])
                .filter(|rgb| *rgb == u32::from_le_bytes([17, 95, 223, 0]))
                .count();
            assert!(bounce > 1024);
            assert_eq!(
                reflections[rays + 6 * center + 5].to_le_bytes(),
                [17, 95, 223, 0]
            );
            // Exercise parallel visibility with the same two visible/ray
            // surfaces and a corridor of off-axis non-casting panes. The
            // black mirror has no diffuse response but must trace gloss.
            let black = Draw {
                color: [0, 0, 0, 255],
                ..surface
            };
            let mut corridor = vec![black, textured];
            corridor.extend((2..8192).map(|i| Draw {
                placement: Placement::Fixed(pose(100. + f64::from(i), 1.5)),
                surface: Surface::Glass,
                ..surface
            }));
            let mut roughness = vec![1.; corridor.len()];
            roughness[0] = mirror.roughness;
            renderer.reset();
            let (polished, _) = render(&mut renderer, &mut page, &corridor, &roughness, &[])?;
            assert!(polished.current[center][2] > polished.current[center][0]);
            renderer.reset();
            let (plain, _) = render(&mut renderer, &mut page, &[black, textured], &[], &[])?;
            assert_eq!(plain.current[center], [0, 0, 0, 255]);
            // Path starts at the receiver, bounces off the white wall
            // behind the camera, then returns to the emissive receiver.
            // The first intersection alone cannot see the red emission.
            let mut path = LitRenderer::new(device, RtMode::Path)?;
            let white = Draw {
                color: [255; 4],
                ..red
            };
            let emitter = MaterialState::new(
                &openbve_formats::Material {
                    emissive_enabled: true,
                    emissive: [255, 0, 0, 255],
                    ..Default::default()
                },
                None,
                None,
            );
            let source = Draw {
                color: [255; 4],
                material: Some(emitter),
                ..surface
            };
            let (_, path_words) = render(&mut path, &mut page, &[source, white], &[], &[])?;
            let light = path_words[path_words[0] as usize + 16] as usize;
            let records = path_words[light + 17] as usize;
            let returned = (0..4096)
                .filter(|i| {
                    let sample = records + 6 * i;
                    let red = f32::from_bits(path_words[sample + 2]);
                    let green = f32::from_bits(path_words[sample + 3]);
                    red > 0.99 && red > green
                })
                .count();
            assert!(
                returned > 100,
                "only {returned} rays reached the emitter after a diffuse bounce"
            );
            path.set_ray_reconstruction(true)?;
            path.set_route_lighting(Default::default());
            let (_, inputs) = render(&mut path, &mut page, &[surface, white], &[0., 1.], &[])?;
            let light = inputs[inputs[0] as usize + 16] as usize;
            let rgbd = inputs[light + 18] as usize;
            assert!(rgbd > 0);
            // The route's baked diffuse lighting must survive sky occlusion
            // in the linear HDR input even before the vendor denoiser.
            let min_red = (200.0_f32 / 255.0 * 178.0 / 255.0 * 0.82 + 0.055) / 1.055;
            assert!(f32::from_bits(inputs[rgbd + 4 * center]) >= min_red.powf(2.4) - 0.001);
            let distance = f32::from_bits(inputs[rgbd + 4 * center + 3]);
            assert!(
                (1.59..1.61).contains(&distance),
                "glossy hit at {distance} m"
            );
            assert!(
                inputs[rgbd..rgbd + 4 * 4096]
                    .iter()
                    .all(|v| f32::from_bits(*v).is_finite())
            );
            renderer.reset();
            // Partial 8x8 groups must populate the halo and reach the
            // workgroup barrier before inactive lanes return. Exercise both
            // the last corner and a rigid door using a prewarmed BLAS.
            renderer.prewarm(device, &mut page, &[panel])?;
            let partial = renderer.render(
                device,
                Camera {
                    extent: [31, 33],
                    ..camera
                },
                &mut page,
                Scene {
                    draws: &[surface, door],
                    runs: &[],
                    mips: &[],
                    roughness: &[],
                    sun: Vec3::NEG_Z,
                    probes: &[],
                },
            )?;
            let result = partial.read(device)?;
            assert_eq!(result.current[16 * 31 + 15], [50, 40, 30, 255]);
            for corner in [0, 30, 32 * 31, 33 * 31 - 1] {
                assert_eq!(result.current[corner], surface.color);
            }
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
        renderer.set_route_fog(Some(openbve_formats::route::Fog {
            range: Some((0., 1.)),
            color: [32, 71, 126],
        }));
        let (fogged, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_eq!(fogged.current[center + 24], [32, 71, 126, 255]);

        // OpenBVE/Graphics/NewRenderer.cs:320-336 sets both terms to
        // LightGrey (178/255) for the cab, even under coloured route light.
        let environment = |cab_start| Environment {
            background: 0..0,
            cab_start,
            headlamp: pose(0., -1.),
            wetness: 1.,
            darkness: 1.,
            seconds: 1.,
        };
        renderer.reset();
        renderer.set_environment(environment(0));
        let (protected, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_eq!(protected.current[center], surface.color);
        renderer.set_route_fog(None);
        let dim = renderer
            .render(
                device,
                camera,
                &mut page,
                Scene {
                    draws: &[surface],
                    runs: &[],
                    mips: &[],
                    roughness: &[],
                    sun: Vec3::Y,
                    probes: &[],
                },
            )?
            .read(device)?;
        assert_eq!(dim.current[center], [140, 112, 84, 255]);
        for cab_start in [0, 1] {
            renderer.reset();
            renderer.set_environment(environment(cab_start));
            let wall = Draw {
                meshlet: mesh(&interior),
                ..surface
            };
            let frame = renderer.render(
                device,
                camera,
                &mut page,
                Scene {
                    draws: &[wall],
                    runs: &[],
                    mips: &[],
                    roughness: &[],
                    sun: Vec3::Y,
                    probes: &[],
                },
            )?;
            let words = device.queue().read_buffer(&frame.buffer)?;
            let header = words[words[0] as usize + 16] as usize;
            let g = words[header + 1] as usize;
            for row in [12, 31, 32, 52] {
                let normal_y = f32::from_bits(words[g + (row * 64 + 32) * 8 + 5]);
                assert!(
                    (normal_y - 1.).abs() < 1e-5,
                    "camera-height seam at row {row}, normal Y was {normal_y}"
                );
            }
            if cab_start == 0 {
                let pixels = frame.read(device)?;
                assert!(pixels.current.iter().all(|&c| c == surface.color));
            }
        }
        renderer.set_environment(environment(0));
        // A one-pixel status indicator must stay sharp and stationary
        // through all TAA phases. Switching it off leaves no history.
        renderer.set_coverage_samples(1)?;
        let indicator = Draw {
            meshlet: wire,
            placement: Placement::Fixed(pose(1. / 64., 1.)),
            color: [255, 255, 255, 255],
            ..surface
        };
        for _ in 0..16 {
            let (lit, _) = render(&mut renderer, &mut page, &[surface, indicator], &[], &[])?;
            assert_eq!(lit.rgba[center], indicator.color);
            assert_eq!(lit.rgba[center - 1], surface.color);
            assert_eq!(lit.rgba[center + 1], surface.color);
            assert!(lit.motion[center].length() < 1e-4);
        }
        let (off, _) = render(&mut renderer, &mut page, &[surface], &[], &[])?;
        assert_eq!(off.rgba[center], surface.color);
        // NewRenderer.cs:337–363 and ObjectLibrary.GetSortedPolygons.
        // Two half-transparent glyphs in one plane must resolve in stable
        // declaration order, regardless of the atomic bin insertion order.
        let red = Draw {
            surface: Surface::Glass,
            color: [255, 0, 0, 128],
            ..indicator
        };
        let blue = Draw {
            color: [0, 0, 255, 128],
            ..red
        };
        let black = Draw {
            color: [0, 0, 0, 255],
            ..surface
        };
        for (back, front, expected) in [
            (red, blue, [64, 0, 128, 255]),
            (blue, red, [128, 0, 64, 255]),
            (
                red,
                Draw {
                    placement: Placement::Fixed(pose(1. / 64., 1.25)),
                    ..blue
                },
                [128, 0, 64, 255],
            ),
        ] {
            let (stacked, _) = render(&mut renderer, &mut page, &[black, back, front], &[], &[])?;
            assert_eq!(stacked.rgba[center], expected);
        }
        if !inline {
            renderer.set_classic(true)?;
            renderer.set_environment(environment(0));
            let (classic, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
            assert_eq!(classic.current[center], protected.current[center]);
            renderer.set_classic(false)?;
        }
        renderer.reset();
        renderer.set_environment(environment(2));
        let (enhanced, _) = render(&mut renderer, &mut page, &[surface, door], &[], &[])?;
        assert_ne!(enhanced.current[center], protected.current[center]);
        // Simulate a tinted windscreen at the front of a protected 3D cab.
        // Same tint as the opaque receiver isolates geometry from WBOIT colour.
        let pane = Draw {
            surface: Surface::Glass,
            placement: Placement::Fixed(pose(0., 0.75)),
            color: [200, 160, 120, 32],
            ..surface
        };
        renderer.reset();
        renderer.set_environment(environment(1));
        let (behind, _) = render(&mut renderer, &mut page, &[surface, pane], &[], &[])?;
        assert_ne!(behind.current[center], protected.current[center]);
        renderer.reset();
        renderer.set_environment(environment(1));
        let (clear, _) = render(&mut renderer, &mut page, &[surface], &[], &[])?;
        assert_eq!(behind.current[center], clear.current[center]);
    }
    Ok(())
}

#[test]
fn rt_policy() -> Result<()> {
    for (arg, mode) in [
        ("auto", RtMode::Auto),
        ("on", RtMode::On),
        ("path", RtMode::Path),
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

#[cfg(windows)]
#[test]
fn twin_wall_lamps_illuminate_a_250m_walkway() -> Result<()> {
    use openbve_formats::{Material, route::Lighting};
    use openbve_rhi::Device;
    let device = openbve_rhi::dx12::Dx12Device::new_with_validation(AdapterPreference::Auto)?;
    let mut atlas = MeshAtlas::default();
    let mut floor = quad(4.);
    for v in &mut floor.vertices {
        v.position = DVec3::new(v.position.x, -2., (v.position.y + 2.) * 62.5);
        v.normal = DVec3::Y;
    }
    let floor = atlas.insert(&floor)?;
    let mut wall = quad(125.);
    for v in &mut wall.vertices {
        v.position = DVec3::new(0., v.position.y, v.position.x + 125.);
    }
    let walls = atlas.insert(&wall)?;
    let mut strip = quad(0.15);
    for v in &mut strip.vertices {
        v.position.y *= 0.05;
    }
    let lamp = atlas.insert(&strip)?;
    let mut page = RoutePage::upload(&device, &atlas)?;
    let material = MaterialState::new(
        &Material {
            daytime: Some("fluorescent.bmp".into()),
            ..Default::default()
        },
        None,
        None,
    );
    let mut draws = vec![Draw {
        meshlet: &floor[0].lods[0].meshlets[0],
        placement: Placement::Fixed(pose(0., 0.)),
        surface: Surface::Opaque,
        color: [180, 180, 180, 255],
        mip: None,
        material: None,
    }];
    for x in [-3.2, 3.2] {
        draws.push(Draw {
            meshlet: &walls[0].lods[0].meshlets[0],
            placement: Placement::Fixed(pose(x, 0.)),
            ..draws[0]
        });
    }
    for z in (-90..=250)
        .step_by(15)
        .filter(|&z| z != 195 && z != 210)
        .chain([200])
    {
        for x in [-3., 3.] {
            let mut location = pose(x, z as f64);
            location.position.0.y = 1.;
            draws.push(Draw {
                meshlet: &lamp[0].lods[0].meshlets[0],
                placement: Placement::Fixed(location),
                material: Some(material),
                color: [255; 4],
                ..draws[0]
            });
        }
    }
    // Oblique orthographic inspection resolves the whole walkway at equal
    // density. Locate receivers by world position to account for TAA jitter.
    let mut eye = pose(0., 0.);
    eye.orientation =
        Orientation64::from_direction_up(DVec3::new(0., -0.5, 0.75f64.sqrt()), DVec3::Y)
            .ok_or_else(|| anyhow::anyhow!("inspection pose"))?;
    let camera = Camera {
        eye,
        projection: orthographic_lh(-4., 4., -5., 130., 0.1, 300., DepthMode::ReverseZ)?,
        extent: [64, 1080],
    };
    for mode in [RtMode::Off, RtMode::On] {
        if mode == RtMode::On && device.capabilities().ray_tracing != RayTracingTier::InlineRayQuery
        {
            continue;
        }
        let mut renderer = LitRenderer::new(&device, mode)?;
        renderer.set_route_lighting(Lighting {
            ambient: Some([0; 3]),
            directional: Some([0; 3]),
            ..Default::default()
        });
        renderer.set_environment(Environment {
            background: 0..0,
            cab_start: draws.len(),
            headlamp: pose(100., 0.),
            wetness: 0.,
            darkness: 0.,
            seconds: 0.,
        });
        let frame = renderer.render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &draws,
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: Vec3::Y,
                probes: &[],
            },
        )?;
        let raw = frame.read(&device)?;
        let words = device.queue().read_buffer(&frame.buffer)?;
        let header = words[words[0] as usize + 16] as usize;
        let base = words[header + 1] as usize;
        let values = [15., 45., 90., 150., 200.].map(|z| {
            raw.current
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    let p = base + 8 * i;
                    let x = f32::from_bits(words[p]);
                    let depth = f32::from_bits(words[p + 2]);
                    ((x.abs() - 2.).abs() < 0.14 && (depth - z).abs() < 0.16).then_some(c[0])
                })
                .max()
                .unwrap_or_default()
        });
        // All lamps at -15 m and farther behind are entirely outside
        // the near plane. Count distinct records referenced by the grid.
        let table = words[header + 35] as usize;
        let size = words[header + 34] as usize;
        let records: std::collections::HashSet<_> = words
            [words[table] as usize..words[table + size] as usize]
            .iter()
            .collect();
        assert_eq!(records.len(), 32);
        eprintln!("{mode:?} walkway {values:?}");
        assert!(
            values[4] > 0 && values.windows(2).all(|p| p[0] >= p[1] && p[0] - p[1] < 32),
            "{values:?}"
        );
    }
    Ok(())
}
