use super::*;
use anyhow::{Result, anyhow};
use openbve_formats::TransparencyClass;
use openbve_rhi::{AdapterPreference, CommandEncoder, Queue, Shader};

fn image(width: u32, height: u32, alpha: &[u8]) -> RawImageRgba8 {
    RawImageRgba8 {
        width,
        height,
        rgba: alpha.iter().flat_map(|&a| [255, 0, 0, a]).collect(),
        transparency: TransparencyClass::PartialCutout,
    }
}

// assets/Shaders/default.frag:292–300 centers the A2C ramp on 0.5.
// Four adjacent boxes have 3, 3, 2 and 0 covered texels. The third
// rounds to 128, so scaling must recover 1/2 coverage instead of 3/4.
#[test]
fn preserves_cutout_area_without_inflating_smooth_alpha() -> Result<()> {
    let mut source = image(
        8,
        2,
        &[
            255, 255, 255, 255, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 0, 0,
        ],
    );
    // OpenBveApi/Textures/Textures.Functions.cs:559–578 fills a matched
    // RGBAlpha texel with the previous RGB before mip generation.
    for pixel in source.rgba.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
            *pixel = [0, 0, 255, 255];
        }
    }
    assert_eq!(source.apply_color_key([0, 0, 255])?, 8);
    assert_eq!(source.transparency, TransparencyClass::PartialCutout);
    let mut smooth = source.clone();
    smooth.transparency = TransparencyClass::SmoothAlpha;
    smooth.rgba[3] = 254;
    let smooth_levels = levels(smooth, Compression::Bc7)?;
    assert_eq!(smooth_levels[1].rgba[11], 128);
    let levels = levels(source, Compression::Bc7)?;
    assert_eq!(&levels[1].rgba[12..], &[255, 0, 0, 0]);
    let alpha = |i: usize| {
        levels[i]
            .rgba
            .iter()
            .skip(3)
            .step_by(4)
            .copied()
            .collect::<Vec<_>>()
    };
    assert_eq!(alpha(0).iter().filter(|&&a| a >= 128).count(), 8);
    assert_eq!(alpha(1).iter().filter(|&&a| a >= 128).count(), 2);
    assert_eq!(alpha(3), [128]); // equal error either way at 1x1, keep unscaled
    Ok(())
}

#[test]
fn non_power_of_two_mips_use_every_texel_and_pad_only_blocks() -> Result<()> {
    let mut source = image(3, 1, &[0, 0, 255]);
    source.transparency = TransparencyClass::SmoothAlpha;
    source.rgba[0..8].fill(0);
    let pyramid = levels(source.clone(), Compression::Bc7)?;
    assert_eq!(pyramid[1].rgba, [255, 0, 0, 85]);
    for format in [Compression::Bc4, Compression::Bc5, Compression::Bc7] {
        let chain = transcode(TextureId(3), source.clone(), format)?;
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].key().level, 1);
        assert_eq!(&chain[0].words()[..3], &[1, 1, format as u32]);
        assert_eq!(&chain[1].words()[..3], &[3, 1, format as u32]);
        assert_eq!(
            chain[1].words().len(),
            if format == Compression::Bc4 { 5 } else { 7 }
        );
    }
    assert!(
        transcode(
            TextureId(1),
            image(u32::MAX, u32::MAX, &[]),
            Compression::Bc4
        )
        .is_err()
    );
    assert!(transcode(TextureId(2), image(2, 1, &[0]), Compression::Bc7).is_err());
    Ok(())
}

#[test]
fn standard_block_layouts() -> Result<()> {
    let encode = |format| transcode(TextureId(2), image(4, 4, &[255; 16]), format);
    // Constant red uses index zero in every texel. BC7 mode 6 has one
    // p-bit per endpoint. Both are 1 to keep alpha exactly 255.
    assert_eq!(&encode(Compression::Bc4)?[0].words()[3..], &[65535, 0]);
    assert_eq!(
        &encode(Compression::Bc5)?[0].words()[3..],
        &[65535, 0, 0, 0]
    );
    assert_eq!(
        &encode(Compression::Bc7)?[0].words()[3..],
        &[0x001fffc0, 0xfffe0000, 1, 0]
    );
    Ok(())
}

#[test]
fn shutdown_with_pending_levels_does_not_wait_for_a_consumer() -> Result<()> {
    let worker = Transcoder::new(1)?;
    assert!(worker.try_recv()?.is_none());
    assert!(
        worker
            .try_submit(TextureId(0), image(1, 1, &[]), Compression::Bc4)
            .is_err()
    );
    assert!(
        worker
            .try_submit(TextureId(1), image(8, 8, &[255; 64]), Compression::Bc5)?
            .is_none()
    );
    assert_eq!(worker.recv()?.key().level, 3);
    drop(worker);
    Ok(())
}

fn verify_cutout<D: Device>(device: &D, cache: &mut MipCache<'_, D>) -> Result<()> {
    // First block is opaque, second contains only transparent texels.
    // Linear filtering must cross the block boundary and wrap at U=0.
    let chain = transcode(
        TextureId(10),
        image(8, 1, &[255, 255, 255, 255, 0, 0, 0, 0]),
        Compression::Bc7,
    )?;
    cache.upload(&chain[0])?;
    cache.upload(&chain[1])?;
    let first = chain[0].key();
    let second = chain[1].key();
    let third = chain[2].key();
    assert!(cache.get(first).is_some());
    cache.upload(&chain[2])?;
    assert!(cache.get(second).is_none());
    let levels = cache
        .get_many(&[third, first])
        .ok_or_else(|| anyhow!("LRU order"))?;
    assert_eq!(device.queue().read_buffer(levels[0])?, chain[2].words());
    assert_eq!(device.queue().read_buffer(levels[1])?, chain[0].words());
    let too_large = transcode(TextureId(11), image(16, 1, &[0; 16]), Compression::Bc7)?;
    assert!(matches!(
        cache.upload(&too_large[4]),
        Err(TextureError::Budget(76))
    ));
    assert_eq!(cache.resident_bytes(), 56);
    cache.upload(&chain[3])?;
    assert_eq!(cache.resident_bytes(), 44);
    let mut packet = vec![0; 4];
    packet.extend(
        device.queue().read_buffer(
            cache
                .get(chain[3].key())
                .ok_or_else(|| anyhow!("missing level"))?,
        )?,
    );
    let storage = device.create_buffer(BufferKind::Storage, &packet)?;
    let source = format!(
        "{SAMPLE_WGSL}
        @group(0) @binding(0) var<storage,read_write> data:array<u32>;
        @compute @workgroup_size(4) fn filter_test(@builtin(global_invocation_id) id:vec3<u32>) {{
            let uv=vec2<f32>(f32(id.x)/4.0-1.0,0.0);
            data[id.x]=u32(round(256.0*filter_mip(4u,uv).a));
        }}"
    );
    let pipeline = device.create_compute_pipeline(Shader::new(&source, "filter_test"))?;
    let mut encoder = device.create_encoder();
    encoder.dispatch(&pipeline, &storage, [1, 1, 1])?;
    device.queue().submit(encoder)?;
    assert_eq!(
        &device.queue().read_buffer(&storage)?[..4],
        &[128, 256, 128, 0]
    );
    Ok(())
}

fn stream_and_sample<D: Device>(device: &D) -> Result<()> {
    let worker = Transcoder::new(2)?;
    let source = format!(
        "{SAMPLE_WGSL}
    @group(0) @binding(0) var<storage, read_write> data:array<u32>;
    @compute @workgroup_size(16) fn test_sample(@builtin(global_invocation_id) id:vec3<u32>) {{
        let uv=(vec2<f32>(f32(id.x%4u),f32(id.x/4u))+0.5)/4.0;
        let color=vec4<u32>(round(sample_mip(16u,uv)*255.0));
        data[id.x]=color.r | (color.g<<8u) | (color.b<<16u) | (color.a<<24u);
    }}"
    );
    let pipeline = device.create_compute_pipeline(Shader::new(&source, "test_sample"))?;
    let mut cache = MipCache::new(device, 56);
    let queue = device.queue();
    for format in [Compression::Bc4, Compression::Bc5, Compression::Bc7] {
        let id = TextureId(format as u64);
        let mut pixels = image(4, 4, &[255; 16]);
        pixels.transparency = TransparencyClass::Opaque;
        // Descending red exercises anchor-index inversion in mode 6 and
        // BC4 indices straddling the word boundary at texel five.
        for (i, p) in pixels.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[0] = 255 - i as u8 * 17;
            p[1] = i as u8 * 17;
        }
        assert!(worker.try_submit(id, pixels, format)?.is_none());
        for level in (0..3).rev() {
            let mip = worker.recv()?;
            let key = MipKey { texture: id, level };
            assert_eq!(mip.key(), key);
            cache.upload(&mip)?;
            assert!(cache.resident_bytes() <= 56);
            assert_eq!(
                cache.resolve(MipKey {
                    texture: id,
                    level: 0
                }),
                Some(key)
            );
            let resident = cache
                .get(key)
                .ok_or_else(|| anyhow!("missing resident mip"))?;
            let words = queue.read_buffer(resident)?;
            assert_eq!(words, mip.words());
            if level != 0 {
                continue;
            }
            let mut packet = vec![0; 16];
            packet.extend(words);
            let storage = device.create_buffer(BufferKind::Storage, &packet)?;
            let mut encoder = device.create_encoder();
            encoder.dispatch(&pipeline, &storage, [1, 1, 1])?;
            queue.submit(encoder)?;
            let result = queue.read_buffer(&storage)?;
            for (i, &value) in result[..16].iter().enumerate() {
                let [r, g, b, a] = value.to_le_bytes();
                let error = if format == Compression::Bc7 { 3 } else { 18 };
                assert!(
                    r.abs_diff(255 - i as u8 * 17) <= error,
                    "red {r} at {i}, {format:?}"
                );
                if format == Compression::Bc4 {
                    assert_eq!(g, 0)
                } else {
                    assert!(g.abs_diff(i as u8 * 17) <= error);
                }
                assert!(b <= 1);
                assert_eq!(a, 255);
            }
        }
        assert!(
            cache
                .get(MipKey {
                    texture: id,
                    level: 2
                })
                .is_none()
        );
    }
    verify_cutout(device, &mut cache)
}

#[cfg(windows)]
#[test]
fn warp_residency_and_sampling() -> Result<()> {
    stream_and_sample(&openbve_rhi::dx11::Dx11Device::new(
        AdapterPreference::Warp,
    )?)?;
    stream_and_sample(&openbve_rhi::dx12::Dx12Device::new(
        AdapterPreference::Warp,
    )?)
}

#[test]
fn vulkan_residency_and_sampling() -> Result<()> {
    match openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(reason)) => {
            eprintln!("Skipping Vulkan: {reason}");
            Ok(())
        }
        device => stream_and_sample(&device?),
    }
}

#[test]
fn bc7_debug_preview_decodes_anchor_and_odd_edges() -> Result<()> {
    let mut src = image(5, 3, &[255; 15]);
    src.rgba[0..4].copy_from_slice(&[0, 0, 0, 0]);
    preview_bc7(&mut src)?;
    assert_eq!(src.rgba[3], 0);
    assert_eq!(src.rgba[15 * 4 - 1], 255);
    assert!(src.rgba[14 * 4] >= 254);
    Ok(())
}
