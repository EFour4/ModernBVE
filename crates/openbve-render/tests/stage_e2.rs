//! Stage E2 GPU integration tests:
//! 1. Wiper-cleared 3D cab windscreen raindrops (swept arc stays clear, unswept corners &
//!    unswept sectors stay wet, cab instrument panel `finish == 7u` stays 100% untouched).
//! 2. Asymmetric twin-lamp Low Beam vs High Beam headlights (near-track vs 140 m distant wall).
//! 3. Wet rail/platform specular reflections vs dry matte surfaces.

use glam::{DVec3, Vec3};
use openbve_formats::{Material, MeshVertex, StaticMesh32};
use openbve_math::{DepthMode, Orientation64, Radians64, WorldPos64, perspective_lh};
use openbve_render::{
    Camera, Draw, Finish, MaterialState, Placement, Pose, Surface,
    geometry::MeshAtlas,
    lighting::{Atmosphere, Environment, LitRenderer, RoutePage, RtMode, Scene, SkyMode},
};
use openbve_rhi::AdapterPreference;

fn wall_quad(x0: f64, y0: f64, x1: f64, y1: f64, z: f64) -> StaticMesh32 {
    StaticMesh32 {
        vertices: [
            DVec3::new(x0, y0, z),
            DVec3::new(x1, y0, z),
            DVec3::new(x1, y1, z),
            DVec3::new(x0, y1, z),
        ]
        .map(|position| MeshVertex {
            position,
            normal: DVec3::NEG_Z,
            ..Default::default()
        })
        .to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

fn horizontal_quad(x0: f64, x1: f64, y: f64, z0: f64, z1: f64) -> StaticMesh32 {
    StaticMesh32 {
        vertices: [
            DVec3::new(x0, y, z0),
            DVec3::new(x1, y, z0),
            DVec3::new(x1, y, z1),
            DVec3::new(x0, y, z1),
        ]
        .map(|position| MeshVertex {
            position,
            normal: DVec3::Y,
            ..Default::default()
        })
        .to_vec(),
        indices: vec![0, 2, 1, 0, 3, 2],
        ..Default::default()
    }
}

fn mean_abs_diff(
    a: &[[u8; 4]],
    b: &[[u8; 4]],
    filter: impl Fn(usize, usize) -> bool,
    w: usize,
) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    for (i, (&pa, &pb)) in a.iter().zip(b.iter()).enumerate() {
        let x = i % w;
        let y = i / w;
        if filter(x, y) {
            let d = (f32::from(pa[0]) - f32::from(pb[0])).abs()
                + (f32::from(pa[1]) - f32::from(pb[1])).abs()
                + (f32::from(pa[2]) - f32::from(pb[2])).abs();
            sum += d / (3.0 * 255.0);
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / (count as f32)
    }
}

fn mean_luma(rgba: &[[u8; 4]], filter: impl Fn(usize, usize) -> bool, w: usize) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    for (i, &[r, g, b, _]) in rgba.iter().enumerate() {
        let x = i % w;
        let y = i / w;
        if filter(x, y) {
            sum += 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        sum / (count as f32 * 255.0)
    }
}

#[cfg(windows)]
#[test]
fn wiper_clear_mask_dual_beam_headlights_and_wet_reflections() -> anyhow::Result<()> {
    let device = openbve_rhi::dx12::Dx12Device::new_with_validation(AdapterPreference::Auto)?;
    let mut atlas = MeshAtlas::default();
    let backdrop =
        atlas.insert(&wall_quad(-20.0, -10.0, 20.0, 12.0, 16.0))?[0].lods[0].meshlets[0].clone();
    let cab_dash =
        atlas.insert(&wall_quad(-4.0, -2.5, 4.0, -0.75, 2.0))?[0].lods[0].meshlets[0].clone();
    let far_wall =
        atlas.insert(&wall_quad(-30.0, -8.0, 30.0, 16.0, 140.0))?[0].lods[0].meshlets[0].clone();
    let near_wall =
        atlas.insert(&wall_quad(-10.0, -4.0, 10.0, 2.0, 18.0))?[0].lods[0].meshlets[0].clone();
    let platform = atlas.insert(&horizontal_quad(-12.0, 12.0, -1.5, 3.0, 40.0))?[0].lods[0]
        .meshlets[0]
        .clone();
    let mut page = RoutePage::upload(&device, &atlas)?;

    let w = 96usize;
    let h = 96usize;
    let camera = Camera {
        eye: Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        },
        projection: perspective_lh(
            Radians64(60f64.to_radians()),
            1.0,
            0.1,
            300.0,
            DepthMode::ReverseZ,
        )?,
        extent: [w as u32, h as u32],
    };
    let origin = Pose {
        position: WorldPos64(DVec3::ZERO),
        orientation: Orientation64::IDENTITY,
    };

    let mut renderer = LitRenderer::new(&device, RtMode::Off)?;
    renderer.set_shadow_resolution(64)?;
    renderer.set_route_lighting(openbve_formats::route::Lighting {
        ambient: Some([120, 120, 125]),
        directional: Some([140, 140, 145]),
        ..Default::default()
    });

    // -------------------------------------------------------------------------
    // 1. 3D Cab Windscreen Rain + Wiper Clear Mask (left half wiped, right half
    //    & upper unswept corners wet, cab dashboard untouched).
    // -------------------------------------------------------------------------
    let mut cab_mat = MaterialState::new(&Material::default(), None, None);
    cab_mat.finish = Finish::Protected;
    cab_mat.emission = [0, 180, 70];
    let draws_cab = [
        Draw {
            meshlet: &backdrop,
            placement: Placement::Fixed(origin),
            color: [70, 78, 88, 255],
            surface: Surface::Opaque,
            mip: None,
            material: None,
        },
        Draw {
            meshlet: &cab_dash,
            placement: Placement::Fixed(origin),
            color: [40, 44, 48, 255],
            surface: Surface::Opaque,
            mip: None,
            material: Some(cab_mat),
        },
    ];
    let mut render_cab = |atm: Atmosphere| -> anyhow::Result<Vec<[u8; 4]>> {
        renderer.set_environment(Environment {
            background: 0..0,
            cab_start: 1,
            headlamp: origin,
            wetness: atm.rain_intensity,
            darkness: 0.0,
            seconds: f64::from(atm.sim_time),
        });
        renderer.set_atmosphere(atm);
        let scene = Scene {
            draws: &draws_cab,
            runs: &[],
            mips: &[],
            roughness: &[1.0, 1.0],
            sun: Vec3::new(0.2, 0.75, -0.5).normalize(),
            probes: &[],
        };
        let frame = renderer.render(&device, camera, &mut page, scene)?;
        Ok(frame.read(&device)?.rgba)
    };

    let dry = render_cab(Atmosphere {
        in_3d_cab: true,
        rain_intensity: 0.0,
        wiper_mask_active: true,
        wiper_mask: [0u32; 4],
        sim_time: 1.5,
        ..Default::default()
    })?;

    // Left 16 sectors wiped clean (0x0000_0000), right 16 sectors saturated (0xFFFF_FFFF).
    let half_wiped = render_cab(Atmosphere {
        in_3d_cab: true,
        rain_intensity: 1.0,
        wiper_mask_active: true,
        wiper_mask: [0x0000_0000, 0x0000_0000, 0xFFFF_FFFF, 0xFFFF_FFFF],
        sim_time: 1.5,
        train_speed_mps: 18.0,
        cab_sway_x: 0.25,
        ..Default::default()
    })?;

    // Swept left arc region (mid-left inside radius [0.16..0.85]): must match dry frame cleanly!
    let wiped_diff = mean_abs_diff(
        &dry,
        &half_wiped,
        |x, y| (20..44).contains(&x) && (34..60).contains(&y),
        w,
    );
    // Unswept right arc region: must show clear raindrop refraction/glint contrast!
    let wet_right_diff = mean_abs_diff(
        &dry,
        &half_wiped,
        |x, y| (52..82).contains(&x) && (28..60).contains(&y),
        w,
    );
    // Unswept upper-left corner (outside wiper blade radius > 0.90): must remain wet!
    let wet_corner_diff = mean_abs_diff(&dry, &half_wiped, |x, y| x < 18 && y < 18, w);
    // Opaque 3D cab dashboard (bottom rows where cab_dash covers pixels -> finish == 7u): must be 100% untouched!
    let dash_diff = mean_abs_diff(
        &dry,
        &half_wiped,
        |x, y| (20..76).contains(&x) && y >= 78,
        w,
    );

    assert!(
        wiped_diff < 0.005,
        "freshly wiped left windscreen arc should match dry frame, got diff={wiped_diff}"
    );
    assert!(
        wet_right_diff > 0.015,
        "unswept right windscreen arc should render visible raindrops, got diff={wet_right_diff}"
    );
    assert!(
        wet_corner_diff > 0.015,
        "unswept upper-left windscreen corner outside wiper arc should stay wet, got diff={wet_corner_diff}"
    );
    assert!(
        dash_diff < 0.002,
        "3D cab instrument dashboard must stay untouched by windscreen raindrops, got diff={dash_diff}"
    );

    // -------------------------------------------------------------------------
    // 2. Asymmetric Twin-Lamp Dual-Beam Headlights (Off vs Low Beam vs High Beam).
    // -------------------------------------------------------------------------
    renderer.set_route_lighting(openbve_formats::route::Lighting {
        ambient: Some([8, 8, 10]),
        directional: Some([0, 0, 0]),
        ..Default::default()
    });
    let mut render_headlight =
        |wall: &openbve_render::geometry::Meshlet, on: bool, high: bool| -> anyhow::Result<f32> {
            let draws = [Draw {
                meshlet: wall,
                placement: Placement::Fixed(origin),
                color: [215, 215, 215, 255],
                surface: Surface::Opaque,
                mip: None,
                material: None,
            }];
            renderer.set_environment(Environment {
                background: 0..0,
                cab_start: draws.len(),
                headlamp: origin,
                wetness: 0.0,
                darkness: 1.0,
                seconds: 10.0,
            });
            renderer.set_atmosphere(Atmosphere {
                tunnel_sky_cut: true,
                sky_cut: 1.0,
                headlight_on: on,
                headlight_high_beam: high,
                ..Default::default()
            });
            let scene = Scene {
                draws: &draws,
                runs: &[],
                mips: &[],
                roughness: &[0.9],
                sun: Vec3::Y,
                probes: &[],
            };
            let frame = renderer.render(&device, camera, &mut page, scene)?;
            let rgba = frame.read(&device)?.rgba;
            Ok(mean_luma(
                &rgba,
                |x, y| (34..62).contains(&x) && (42..64).contains(&y),
                w,
            ))
        };

    let near_off = render_headlight(&near_wall, false, false)?;
    let near_low = render_headlight(&near_wall, true, false)?;
    let far_low = render_headlight(&far_wall, true, false)?;
    let far_high = render_headlight(&far_wall, true, true)?;

    assert!(
        near_low > near_off + 0.12,
        "Low Beam should illuminate 18 m near-track wall brightly (off={near_off}, low={near_low})"
    );
    assert!(
        far_high > far_low + 0.04,
        "High Beam must illuminate 140 m distant wall much brighter than Low Beam (low={far_low}, high={far_high})"
    );

    // -------------------------------------------------------------------------
    // 3. Wet Platform Reflections vs Dry Masonry under Physical Sky.
    // -------------------------------------------------------------------------
    renderer.set_route_lighting(openbve_formats::route::Lighting {
        ambient: Some([110, 120, 135]),
        directional: Some([90, 95, 105]),
        ..Default::default()
    });
    let mut plat_mat = MaterialState::new(&Material::default(), None, None);
    plat_mat.finish = Finish::Masonry;
    plat_mat.roughness = 0.85;
    let mut render_platform = |wetness: f32| -> anyhow::Result<f32> {
        let draws = [Draw {
            meshlet: &platform,
            placement: Placement::Fixed(origin),
            color: [95, 95, 100, 255],
            surface: Surface::Opaque,
            mip: None,
            material: Some(plat_mat),
        }];
        renderer.set_environment(Environment {
            background: 0..0,
            cab_start: draws.len(),
            headlamp: origin,
            wetness,
            darkness: 0.0,
            seconds: 12.0,
        });
        renderer.set_atmosphere(Atmosphere {
            sky: SkyMode::PhysicalAtmosphere,
            cloud_coverage: 0.35,
            atmosphere_haze: 0.25,
            headlight_on: false,
            ..Default::default()
        });
        let scene = Scene {
            draws: &draws,
            runs: &[],
            mips: &[],
            roughness: &[0.85],
            sun: Vec3::new(0.0, 0.35, 0.94).normalize(),
            probes: &[],
        };
        let frame = renderer.render(&device, camera, &mut page, scene)?;
        let rgba = frame.read(&device)?.rgba;
        // Grazing angle across horizontal platform reflects bright forward sun/sky when wet!
        Ok(mean_luma(
            &rgba,
            |x, y| (24..72).contains(&x) && (54..82).contains(&y),
            w,
        ))
    };

    let dry_plat = render_platform(0.0)?;
    let wet_plat = render_platform(1.0)?;
    assert!(
        wet_plat > dry_plat + 0.03,
        "Wet masonry platform should reflect grazing sky/sun specular brighter than dry matte (dry={dry_plat}, wet={wet_plat})"
    );

    Ok(())
}
