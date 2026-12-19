//! Isolate screen-space effects with the same resolved surfaces in every
//! run. This avoids subpixel jitter changing which pixels cast horizons.
use super::{SHADOWS, WGSL, prepare};
use crate::{Camera, Pose, RenderError, lighting::COMMON};
use glam::{DVec3, Mat4, Vec3};
use openbve_math::{Orientation64, WorldPos64};
use openbve_rhi::{
    AdapterPreference, BufferKind, CommandEncoder, Device, Queue, Shader, dx11::Dx11Device,
};

const WIDTH: usize = 64;
const PIXELS: usize = WIDTH * WIDTH;
const CENTER: usize = PIXELS / 2 + WIDTH / 2;
const COLOR: usize = 256;
const DEPTH: usize = COLOR + PIXELS;
const GBUFFER: usize = DEPTH + PIXELS;
const OUTPUT: usize = GBUFFER + 8 * PIXELS;
const SHADOW: usize = OUTPUT + PIXELS;

fn surface() -> Result<Vec<u32>, RenderError> {
    let camera = Camera {
        eye: Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        },
        projection: Mat4::IDENTITY,
        extent: [WIDTH as u32; 2],
    };
    let mut words = vec![0; SHADOW + 4 * 16 * 16 + 74];
    let frame = SHADOW + 4 * 16 * 16;
    words[frame + 65] = 0.45_f32.to_bits();
    words[frame + 68..frame + 74].copy_from_slice(&[
        4,
        1f32.to_bits(),
        0,
        0.8f32.to_bits(),
        1.5f32.to_bits(),
        1,
    ]);
    words[..3].copy_from_slice(&[frame as u32, WIDTH as u32, WIDTH as u32]);
    words[16..32].copy_from_slice(&camera.projection.to_cols_array().map(f32::to_bits));
    words[frame + 4] = COLOR as u32;
    words[frame + 6] = DEPTH as u32;
    words[frame + 16] = 80;
    words[80..91].copy_from_slice(&[
        OUTPUT as u32,
        GBUFFER as u32,
        0,
        0,
        1f32.to_bits(),
        0,
        112,
        SHADOW as u32,
        16,
        192,
        0,
    ]);
    words[112..188].copy_from_slice(&prepare(camera, Vec3::Z, 16, Default::default())?);
    for k in 0..PIXELS {
        let x = (k % WIDTH) as f32 / 32. - 1.;
        let y = 1. - (k / WIDTH) as f32 / 32.;
        words[COLOR + k] = u32::MAX;
        words[DEPTH + k] = 0.5f32.to_bits();
        let g = GBUFFER + 8 * k;
        words[g..g + 8].copy_from_slice(&[x, y, 0.5, 0., 0., 0., -1., 1.].map(f32::to_bits));
    }
    Ok(words)
}

#[test]
fn warp_horizons_probes_and_roughness_gate() -> Result<(), RenderError> {
    let device = Dx11Device::new(AdapterPreference::Warp)?;
    let shader = [COMMON, WGSL].join("\n");
    let pipeline = device.create_compute_pipeline(Shader::new(&shader, "fallback"))?;
    let center = |words: &[u32]| -> Result<[u8; 4], RenderError> {
        let buffer = device.create_buffer(BufferKind::Storage, words)?;
        let mut encoder = device.create_encoder();
        encoder.dispatch(&pipeline, &buffer, [8, 8, 1])?;
        device.queue().submit(encoder)?;
        let lit = device.queue().read_buffer(&buffer)?;
        Ok(lit[OUTPUT + CENTER].to_le_bytes())
    };
    let mut words = surface()?;
    // Sun behind the surface, fully open hemisphere. One red probe
    // centred on the receiver supplies 0.5 additional irradiance.
    assert_eq!(center(&words)?, [64, 64, 64, 255]);
    words[90] = 1;
    words[192..200].copy_from_slice(&[0f32, 0., 0.5, 1., 0.5, 0., 0., 0.].map(f32::to_bits));
    assert_eq!(center(&words)?, [191, 64, 64, 255]);
    words[192] = 2f32.to_bits();
    assert_eq!(center(&words)?, [64, 64, 64, 255]);
    // A small recess raises the horizon in every slice.
    for k in 0..PIXELS {
        if k != CENTER {
            words[GBUFFER + 8 * k + 2] = 0.35f32.to_bits();
            words[DEPTH + k] = 0.35f32.to_bits();
        }
    }
    assert!(center(&words)?[0] < 32);
    // At 45 degrees to the camera a black mirror reflects +X.
    // A red strip intercepts the ray. A rough surface rejects it.
    let mut words = surface()?;
    words[COLOR + CENTER] = 0xff000000;
    for k in CENTER + 8..CENTER + 20 {
        words[COLOR + k] = 0xff0000ff;
        words[GBUFFER + 8 * k + 2] = 0.48f32.to_bits();
        words[DEPTH + k] = 0.48f32.to_bits();
    }
    let g = GBUFFER + 8 * CENTER;
    words[g + 4..g + 7].copy_from_slice(
        &Vec3::new(1., 0., -1.)
            .normalize()
            .to_array()
            .map(f32::to_bits),
    );
    words[g + 7] = 0.45f32.to_bits();
    assert_eq!(center(&words)?, [0, 0, 0, 255]);
    words[g + 7] = 0;
    assert_eq!(center(&words)?, [11, 0, 0, 255]);
    Ok(())
}

#[test]
fn warp_all_cascades_honor_cutout_and_clear() -> Result<(), RenderError> {
    let device = Dx11Device::new(AdapterPreference::Warp)?;
    let clear = device.create_compute_pipeline(Shader::new(SHADOWS, "clear_shadows"))?;
    let shadows = device.create_compute_pipeline(Shader::new(SHADOWS, "shadows"))?;
    let strips = device.create_compute_pipeline(Shader::new(SHADOWS, "shadow_strips"))?;
    // One cutout triangle from the unculled candidate list. Leave
    // both camera-visible lists empty. Exercise the BC7 alpha selector
    // by changing only the P-bit and alpha bits of the first endpoint.
    let metadata = surface()?;
    // Compare the inline path with the strip queue on large triangles.
    const FRAME: usize = 320;
    const MAPS: usize = FRAME + 81;
    for size in [16usize, 512, 1024] {
        let queue = MAPS + 4 * size * size;
        let mut words = vec![0; queue + 4 * 262144];
        words[0] = FRAME as u32;
        if size >= 512 {
            words[FRAME + 79] = queue as u32;
        }
        words[3] = 1;
        words[48..54].copy_from_slice(&[-1., -1., 0.7, 1., 1., 0.7].map(f32::to_bits));
        words[60..65].copy_from_slice(&[3, 1, 0, 0, 0]);
        words[FRAME..FRAME + 3].copy_from_slice(&[112, 144, 152]);
        words[FRAME + 16] = 96;
        words[96 + 6..96 + 9].copy_from_slice(&[224, MAPS as u32, size as u32]);
        for (i, xy) in [[-1., -1.], [1., -1.], [0., 1.]].into_iter().enumerate() {
            let v = 112 + i * 9;
            words[v..v + 3].copy_from_slice(&[xy[0], xy[1], 0.7].map(f32::to_bits));
            words[v + 8] = u32::MAX;
        }
        words[144..147].copy_from_slice(&[0, 1, 2]);
        words[152..157].copy_from_slice(&[160, 0, 1, u32::MAX, 176]);
        words[160..176].copy_from_slice(&Mat4::IDENTITY.to_cols_array().map(f32::to_bits));
        words[176..183].copy_from_slice(&[1, 1, 7, 0x40, 0, 0, 0]);
        words[224..300].copy_from_slice(&metadata[112..188]);
        words[MAPS..queue].fill(u32::MAX);
        for (endpoint, covered) in [(0, false), (0x80fe_0000, true)] {
            words[180] = endpoint;
            let buffer = device.create_buffer(BufferKind::Storage, &words)?;
            let mut encoder = device.create_encoder();
            let groups = size as u32 / 8;
            encoder.dispatch(&clear, &buffer, [groups, groups, 4])?;
            encoder.dispatch(&shadows, &buffer, [1, 4, 1])?;
            if size >= 512 {
                encoder.dispatch(&strips, &buffer, [4096, 1, 1])?;
            }
            device.queue().submit(encoder)?;
            let image = device.queue().read_buffer(&buffer)?;
            assert_eq!(image[FRAME + 80] > 0, size >= 512);
            for cascade in image[MAPS..queue].chunks_exact(size * size) {
                assert_eq!(cascade[0], 0);
                assert_eq!(cascade[size / 2 * size + size / 2] != 0, covered);
                assert!(
                    cascade
                        .iter()
                        .all(|z| (0.0..=1.).contains(&f32::from_bits(*z)))
                );
            }
        }
    }
    Ok(())
}
