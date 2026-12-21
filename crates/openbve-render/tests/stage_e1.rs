//! Stage E1 GPU integration tests: physical atmosphere/clouds, sunset fog tinting,
//! tunnel black-background sky-cut, GPU log-luminance histogram auto-exposure with
//! cab emissive protection, and smooth far-scenery fade-in.

use glam::{DVec3, Vec3};
use openbve_formats::{MeshVertex, StaticMesh32};
use openbve_math::{DepthMode, Orientation64, Radians64, WorldPos64, perspective_lh};
use openbve_render::{
    Camera, Draw, Placement, Pose, Surface,
    geometry::MeshAtlas,
    lighting::{
        Atmosphere, Environment, LitRenderer, LookStyle, RoutePage, RtMode, Scene, SkyMode,
    },
};
use openbve_rhi::{AdapterPreference, Device, Queue};

fn quad(x0: f64, y0: f64, x1: f64, y1: f64, z: f64) -> StaticMesh32 {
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

fn mean_luma(rgba: &[[u8; 4]], filter: impl Fn(usize) -> bool) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0u32;
    for (i, &[r, g, b, _]) in rgba.iter().enumerate() {
        if filter(i) {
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
fn physical_sky_tunnel_sky_cut_auto_exposure_and_far_fade() -> anyhow::Result<()> {
    let device = openbve_rhi::dx12::Dx12Device::new_with_validation(AdapterPreference::Auto)?;
    let mut atlas = MeshAtlas::default();
    let floor = atlas.insert(&quad(-1.0, -3.0, 1.0, -2.5, 8.0))?[0].lods[0].meshlets[0].clone();
    let wall = atlas.insert(&quad(-6.0, -3.0, 6.0, 3.0, 8.0))?[0].lods[0].meshlets[0].clone();
    let cab_panel = atlas.insert(&quad(-1.5, -1.5, 1.5, -0.6, 2.0))?[0].lods[0].meshlets[0].clone();
    let mut page = RoutePage::upload(&device, &atlas)?;

    let camera = Camera {
        eye: Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        },
        projection: perspective_lh(
            Radians64(60f64.to_radians()),
            64.0 / 64.0,
            0.1,
            200.0,
            DepthMode::ReverseZ,
        )?,
        extent: [64, 64],
    };
    let origin = Pose {
        position: WorldPos64(DVec3::ZERO),
        orientation: Orientation64::IDENTITY,
    };

    let mut renderer = LitRenderer::new(&device, RtMode::Off)?;
    renderer.set_shadow_resolution(64)?;
    renderer.set_route_lighting(openbve_formats::route::Lighting {
        ambient: Some([178, 178, 178]),
        directional: Some([178, 178, 178]),
        ..Default::default()
    });

    // 1. Physical Sky renders non-black sunset atmosphere on empty sky pixels (top rows)
    //    and suppresses sky completely when tunnel_sky_cut = 1.0.
    let floor_draw = Draw {
        meshlet: &floor,
        placement: Placement::Fixed(origin),
        surface: Surface::Opaque,
        color: [80, 80, 80, 255],
        mip: None,
        material: None,
    };
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 0.0,
        seconds: 1.0,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::Photorealistic,
        sky: SkyMode::PhysicalAtmosphere,
        tunnel_sky_cut: true,
        sky_cut: 0.0,
        solar_ephemeris: true,
        solar_intensity: 0.9,
        solar_tint: Vec3::new(1.0, 0.55, 0.25),
        cloud_coverage: 0.35,
        atmosphere_haze: 0.3,
        headlight_on: false,
        ..Default::default()
    });
    let sunset_sun = Vec3::new(0.0, 0.08, 0.996).normalize();
    let frame_sky = renderer.render(
        &device,
        camera,
        &mut page,
        Scene {
            draws: &[floor_draw],
            runs: &[],
            mips: &[],
            roughness: &[],
            sun: sunset_sun,
            probes: &[],
        },
    )?;
    let sky_rgba = frame_sky.read(&device)?.rgba;
    let sunset_sky_luma = mean_luma(&sky_rgba, |i| i < 64 * 24);
    assert!(
        sunset_sky_luma > 0.15,
        "expected bright sunset physical sky, got luma={sunset_sky_luma}"
    );

    // 2. Tunnel sky-cut attenuates directional sunlight & outdoor sky fill inside underground sections.
    let wall_draw = Draw {
        meshlet: &wall,
        placement: Placement::Fixed(origin),
        surface: Surface::Opaque,
        color: [200, 200, 200, 255],
        mip: None,
        material: None,
    };
    let sun_front = Vec3::new(0.0, 0.45, -0.89).normalize();

    renderer.reset();
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 0.0,
        seconds: 2.0,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::Photorealistic,
        sky: SkyMode::PhysicalAtmosphere,
        tunnel_sky_cut: true,
        sky_cut: 0.0,
        solar_ephemeris: true,
        solar_intensity: 1.0,
        solar_tint: Vec3::ONE,
        headlight_on: false,
        ..Default::default()
    });
    let day_wall = renderer
        .render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &[wall_draw],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: sun_front,
                probes: &[],
            },
        )?
        .read(&device)?
        .rgba;
    let day_luma = mean_luma(&day_wall, |i| {
        let (x, y) = (i % 64, i / 64);
        (16..48).contains(&x) && (16..48).contains(&y)
    });

    renderer.reset();
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 1.0,
        seconds: 3.0,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::Photorealistic,
        sky: SkyMode::PhysicalAtmosphere,
        tunnel_sky_cut: true,
        sky_cut: 1.0,
        solar_ephemeris: true,
        solar_intensity: 1.0,
        solar_tint: Vec3::ONE,
        headlight_on: false,
        ..Default::default()
    });
    let tunnel_wall = renderer
        .render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &[wall_draw],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: sun_front,
                probes: &[],
            },
        )?
        .read(&device)?
        .rgba;
    let tunnel_luma = mean_luma(&tunnel_wall, |i| {
        let (x, y) = (i % 64, i / 64);
        (16..48).contains(&x) && (16..48).contains(&y)
    });
    assert!(
        day_luma > 0.50 && tunnel_luma < 0.08,
        "tunnel sky-cut must block outdoor daylight leakage: day={day_luma} tunnel={tunnel_luma}"
    );

    // 3. GPU Log-Luminance Histogram Auto-Exposure: clamps cleanly in [ev_min, ev_max],
    //    lifts in dark tunnels, adapts smoothly down in bright sunlight, and protects cab displays.
    let mut cab_mat =
        openbve_render::MaterialState::new(&openbve_formats::Material::default(), None, None);
    cab_mat.unlit = true;
    cab_mat.emission = [255, 255, 255];
    let cab_draw = Draw {
        meshlet: &cab_panel,
        placement: Placement::Fixed(origin),
        surface: Surface::Opaque,
        color: [0, 220, 120, 255],
        mip: None,
        material: Some(cab_mat),
    };

    renderer.reset();
    let read_ev = |frame: &openbve_render::Frame<openbve_rhi::dx12::Dx12Device>| -> anyhow::Result<(f32, f32, u32)> {
        let off = frame
            .exposure_state
            .ok_or_else(|| anyhow::anyhow!("missing exposure_state offset"))? as usize;
        let words = device.queue().read_buffer(&frame.buffer)?;
        Ok((
            f32::from_bits(words[off]),
            f32::from_bits(words[off + 1]),
            words[off + 3],
        ))
    };

    // Frame 0 in dark tunnel -> snaps high exposure near ev_max = 2.4.
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 1.0,
        seconds: 10.0,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::Photorealistic,
        sky: SkyMode::PhysicalAtmosphere,
        tunnel_sky_cut: true,
        sky_cut: 1.0,
        auto_exposure: true,
        ev_min: 0.45,
        ev_max: 2.40,
        dt_seconds: 0.0,
        headlight_on: false,
        ..Default::default()
    });
    let f_dark = renderer.render(
        &device,
        camera,
        &mut page,
        Scene {
            draws: &[wall_draw, cab_draw],
            runs: &[],
            mips: &[],
            roughness: &[],
            sun: sun_front,
            probes: &[],
        },
    )?;
    let (ev_dark, _, valid_dark) = read_ev(f_dark)?;
    assert_eq!(valid_dark, 1);
    assert!(
        (1.6..=2.401).contains(&ev_dark),
        "expected dark tunnel EV lift within clamp, got {ev_dark}"
    );

    // Frame 1 exiting into bright sunlight (dt = 0.25 s): smooth partial adaptation downward, not instant snap.
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 0.0,
        seconds: 10.25,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::Photorealistic,
        sky: SkyMode::PhysicalAtmosphere,
        tunnel_sky_cut: true,
        sky_cut: 0.0,
        auto_exposure: true,
        ev_min: 0.45,
        ev_max: 2.40,
        dt_seconds: 0.25,
        headlight_on: false,
        ..Default::default()
    });
    let f_exit = renderer.render(
        &device,
        camera,
        &mut page,
        Scene {
            draws: &[wall_draw, cab_draw],
            runs: &[],
            mips: &[],
            roughness: &[],
            sun: sun_front,
            probes: &[],
        },
    )?;
    let (ev_exit, target_exit, _) = read_ev(f_exit)?;
    assert!(
        ev_exit < ev_dark && ev_exit > target_exit && ev_exit >= 0.45,
        "expected smooth downward adaptation: dark={ev_dark} exit={ev_exit} target={target_exit}"
    );
    // Verify self-emissive 3D cab display pixels at bottom center remain bright and uncrushed.
    let exit_rgba = f_exit.read(&device)?.rgba;
    let cab_green = mean_luma(&exit_rgba, |i| {
        let (x, y) = (i % 64, i / 64);
        (24..40).contains(&x) && (52..62).contains(&y)
    });
    assert!(
        cab_green > 0.40,
        "self-emissive 3D cab display must not be crushed by exterior exposure: {cab_green}"
    );

    // 4. Smooth far-scenery fade-in: dissolve=0 stays opaque on Frame 1, dissolve=255 fades out.
    renderer.reset();
    renderer.set_environment(Environment {
        background: 0..0,
        cab_start: 1,
        headlamp: origin,
        wetness: 0.0,
        darkness: 0.0,
        seconds: 20.0,
    });
    renderer.set_atmosphere(Atmosphere {
        look: LookStyle::BveBrightnessShadows,
        sky: SkyMode::RouteSkyTexture,
        far_fade: true,
        far_fade_start: 150.0,
        far_fade_end: 200.0,
        headlight_on: false,
        ..Default::default()
    });
    renderer.set_draw_dissolve(vec![255]);
    let faded = renderer
        .render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &[wall_draw],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: sun_front,
                probes: &[],
            },
        )?
        .read(&device)?;
    let faded_center_depth = faded.depth[32 * 64 + 32];
    assert_eq!(
        faded_center_depth, 0.0,
        "fully dissolved far draw should not write depth"
    );

    renderer.set_draw_dissolve(vec![0]);
    let solid = renderer
        .render(
            &device,
            camera,
            &mut page,
            Scene {
                draws: &[wall_draw],
                runs: &[],
                mips: &[],
                roughness: &[],
                sun: sun_front,
                probes: &[],
            },
        )?
        .read(&device)?;
    assert!(
        solid.depth[32 * 64 + 32] > 0.0,
        "Frame-1 non-dissolved draw must be immediately opaque"
    );

    Ok(())
}
