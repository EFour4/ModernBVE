use crate::{
    AdapterPreference, BufferKind, CommandEncoder, Device, GraphicsSettings, Queue, Result,
    RhiError, Shader, TextureArray,
};

// Encode the sampled mip level in red. As in material.wgsl, the shader uses
// explicit gradients. The footprint is sixteen texels long but one texel wide.
fn sample_lod(device: &impl Device) -> Result<u32> {
    let texture = TextureArray {
        width: 64,
        height: 64,
        layers: 1,
        mip_levels: 7,
        rgba: (0..7)
            .flat_map(|i| [32 * i, 0, 0, 255].repeat((64 >> i) * (64 >> i)))
            .collect(),
    };
    let source = "
        @group(0) @binding(0) var<storage, read_write> out_pixel:array<u32>;
        @group(0) @binding(1) var tex:texture_2d_array<f32>;
        @group(0) @binding(2) var cc:sampler;
        @group(0) @binding(3) var wc:sampler;
        @group(0) @binding(4) var cw:sampler;
        @group(0) @binding(5) var ww:sampler;
        @compute @workgroup_size(1) fn probe() {
            let dx = vec2f(0.25,0.);
            let dy = vec2f(0.,0.015625);
            let uv = vec2f(0.5);
            out_pixel[0] = pack4x8unorm(textureSampleGrad(tex,cc,uv,0,dx,dy));
            out_pixel[1] = pack4x8unorm(textureSampleGrad(tex,wc,uv,0,dx,dy));
            out_pixel[2] = pack4x8unorm(textureSampleGrad(tex,cw,uv,0,dx,dy));
            out_pixel[3] = pack4x8unorm(textureSampleGrad(tex,ww,uv,0,dx,dy));
        }";
    let pipeline = device.create_sampled_pipeline(Shader::new(source, "probe"), &texture)?;
    let storage = device.create_buffer(BufferKind::Storage, &[0; 4])?;
    let mut encoder = device.create_encoder();
    encoder.dispatch(&pipeline, &storage, [1; 3])?;
    device.queue().submit(encoder)?;
    let pixels = device.queue().read_buffer(&storage)?;
    assert_eq!(pixels, [pixels[0]; 4]);
    assert_eq!(pixels[0] >> 24, 255);
    Ok(pixels[0] & 255)
}

fn check_filtering<D: Device>(
    open: fn(AdapterPreference, bool, GraphicsSettings) -> Result<D>,
) -> Result<()> {
    let mut trilinear = 0;
    for anisotropy in [1, 8] {
        let settings = GraphicsSettings {
            vsync: true,
            anisotropy,
        };
        let device = match open(AdapterPreference::Hardware, true, settings) {
            Err(RhiError::Unavailable(_)) => return Ok(()),
            result => result?,
        };
        let value = sample_lod(&device)?;
        eprintln!("{} {anisotropy}x red={value}", device.adapter_info().name);
        if anisotropy == 1 {
            assert!((126..=130).contains(&value));
            trilinear = value;
        } else if device.capabilities().feature_level == crate::FeatureLevel::Vulkan13 {
            // Vulkan may lack anisotropy and fall back to trilinear sampling.
            assert!(value <= trilinear);
        } else {
            assert!(value < trilinear);
        }
    }
    Ok(())
}

#[test]
fn vulkan_material_gradients() -> Result<()> {
    check_filtering(crate::vulkan::VulkanDevice::new_with_settings)
}

#[cfg(windows)]
#[test]
fn dx11_material_gradients() -> Result<()> {
    check_filtering(crate::dx11::Dx11Device::new_with_settings)
}

#[cfg(windows)]
#[test]
fn dx12_material_gradients() -> Result<()> {
    check_filtering(crate::dx12::Dx12Device::new_with_settings)
}
