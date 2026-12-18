use super::VulkanDevice;
use crate::{
    AdapterPreference, BufferKind, CommandEncoder, Device, Queue, Result, RhiError,
    shader::ShaderError,
};
use naga::{
    back::spv,
    valid::{Capabilities, ValidationFlags, Validator},
};

#[test]
fn anisotropy_respects_optional_features_and_device_limits() {
    use super::sampled::sampler_level;
    let settings = crate::GraphicsSettings::default();
    assert_eq!(sampler_level(settings, false, 16.), 1.);
    assert_eq!(sampler_level(settings, true, 8.), 8.);
    assert_eq!(sampler_level(settings, true, 32.), 16.);
    for (request, expected) in [(0, 1.), (1, 1.), (4, 4.), (255, 16.)] {
        let settings = crate::GraphicsSettings {
            anisotropy: request,
            ..settings
        };
        assert_eq!(sampler_level(settings, true, 16.), expected);
    }
}

#[test]
fn masked_indirect_draws_respect_gpu_count_and_preserve_the_batch() -> Result<()> {
    use crate::{CountedEncoder, Shader, TextureFormat};
    let mut device = match VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    std::rc::Rc::get_mut(&mut device.0)
        .ok_or(RhiError::Driver("unexpected shared test device"))?
        .counted_draws = false;
    let source = "
        @vertex fn vertex(@builtin(vertex_index) id:u32) -> @builtin(position) vec4f {
            return vec4f(select(-1.0, 3.0, id%3u == 1u), select(-1.0, 3.0, id%3u == 2u),
                         select(0.25, 0.75, id >= 3u), 1.0);
        }
        @fragment fn fragment() -> @location(0) vec4f { return vec4f(1.0); }";
    let raster = device.create_render_pipeline(
        Shader::new(source, "vertex"),
        Shader::new(source, "fragment"),
    )?;
    let color = device.create_texture(1, 1, TextureFormat::Rgba8Unorm)?;
    let depth = device.create_texture(1, 1, TextureFormat::Depth32Float)?;
    let indices = device.create_buffer(BufferKind::Index, &[0, 1, 2])?;
    let words = [3, 1, 0, 0, 0, 3, 1, 0, 3, 0];
    let args = device.create_buffer(BufferKind::Indirect, &words)?;
    let count = device.create_buffer(BufferKind::Storage, &[99])?;
    let queue = device.queue();
    for (n, z) in [(0, 0.0_f32), (1, 0.25), (9, 0.75)] {
        let mut cmd = device.create_encoder();
        let change = device.create_buffer(BufferKind::Storage, &[n])?;
        cmd.copy_words(&change, 0, &count, 0, 1)?;
        cmd.draw_indexed_indirect_count(&raster, &color, &depth, &indices, &args, &count)?;
        queue.submit(cmd)?;
        assert_eq!(queue.read_texture(&depth)?, z.to_le_bytes());
        assert_eq!(queue.read_buffer(&args)?, words);
    }
    Ok(())
}

#[test]
fn compute_workgroup_respects_native_limits() -> Result<()> {
    let device = match VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    let limits = &device.0.limits;
    let [x, y, z] = limits.max_compute_work_group_size;
    for dimensions in [[1, 1, z.saturating_add(1)], [x, y, 1]] {
        let [a, b, c] = dimensions;
        if c <= z
            && u64::from(a) * u64::from(b) <= u64::from(limits.max_compute_work_group_invocations)
        {
            continue;
        }
        let wgsl = format!("@compute @workgroup_size({a},{b},{c}) fn main() {{}}");
        assert!(matches!(
            device.create_compute_pipeline(crate::Shader::new(&wgsl, "main")),
            Err(RhiError::Invalid("Vulkan workgroup limit exceeded"))
        ));
    }
    Ok(())
}

/// Use a nonuniform index per invocation. Set one is Vulkan-specific, outside
/// the portable WGSL interface, so validate the fixture directly with Naga.
fn indexed_shader(capacity: u32) -> Result<Vec<u32>> {
    let source = r#"
        struct Item { value:u32 }
        @group(0) @binding(0) var<storage, read_write> output: array<u32>;
        @group(1) @binding(0) var<storage, read_write> heap: binding_array<Item>;
        @compute @workgroup_size(2)
        fn probe(@builtin(local_invocation_index) lane:u32) {
            output[lane] = heap[output[lane]].value;
        }
    "#;
    let module = naga::front::wgsl::parse_str(source)
        .map_err(|e| ShaderError::Parse(e.emit_to_string(source)))?;
    let caps = Capabilities::default()
        | Capabilities::BUFFER_BINDING_ARRAY
        | Capabilities::STORAGE_BUFFER_BINDING_ARRAY
        | Capabilities::STORAGE_BUFFER_BINDING_ARRAY_NON_UNIFORM_INDEXING
        | Capabilities::BUFFER_BINDING_ARRAY_NON_UNIFORM_INDEXING;
    let info = Validator::new(ValidationFlags::all(), caps)
        .validate(&module)
        .map_err(|e| ShaderError::Validation(e.emit_to_string(source)))?;
    let mut options = spv::Options {
        lang_version: (1, 5),
        flags: spv::WriterFlags::empty(),
        ..Default::default()
    };
    // Bind the actual finite descriptor heap size. Naga 29 otherwise emits
    // OpTypeRuntimeArray without the SPIR-V RuntimeDescriptorArray capability.
    options.binding_map.insert(
        naga::ResourceBinding {
            group: 1,
            binding: 0,
        },
        spv::BindingInfo {
            descriptor_set: 1,
            binding: 0,
            binding_array_size: Some(capacity),
        },
    );
    Ok(spv::write_vec(&module, &info, &options, None).map_err(ShaderError::from)?)
}

#[test]
fn indexed_storage_reads_and_reclaims_slots() -> Result<()> {
    let device = match VulkanDevice::new_with_validation(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    if !device.capabilities().bindless {
        return Ok(());
    }
    let code = indexed_shader(device.0.slots.borrow().len() as u32)?;
    let pipeline = device.0.spirv_pipeline(&code, c"probe", device.0.layout)?;
    let left = device.create_buffer(BufferKind::Storage, &[42])?;
    let x = left
        .descriptor_index()
        .ok_or(RhiError::Driver("missing descriptor"))?;
    let right = device.create_buffer(BufferKind::Storage, &[73])?;
    let y = right
        .descriptor_index()
        .ok_or(RhiError::Driver("missing descriptor"))?;
    assert_ne!(x, y);
    let output = device.create_buffer(BufferKind::Storage, &[y, x])?;
    let mut encoder = device.create_encoder();
    encoder.dispatch(&pipeline, &output, [1; 3])?;
    let queue = device.queue();
    queue.submit(encoder)?;
    assert_eq!(queue.read_buffer(&output)?, [73, 42]);
    let retained = left.clone();
    drop(left);
    drop(output);
    let another = device.create_buffer(BufferKind::Storage, &[77])?;
    assert_ne!(another.descriptor_index(), Some(x));
    drop(retained);
    let reused = device.create_buffer(BufferKind::Storage, &[55])?;
    assert_eq!(reused.descriptor_index(), Some(x));
    Ok(())
}

#[test]
fn presentation_reads_only_visible_rgba_words_top_down() -> Result<()> {
    use ash::vk;
    let device = match VulkanDevice::new_with_validation(AdapterPreference::Hardware) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    eprintln!("Vulkan presentation: {:?}", device.adapter_info());
    let pipeline = device.0.presentation_pipeline(
        vk::Format::R8G8B8A8_UNORM,
        crate::Shader::new(crate::shader::TEST_BLIT, "blit"),
    )?;
    let words = [
        0xff0000ff, 0xff00ff00, 0xffff0000, 0xff80ffee, 0xffefefef, 0xff040302, 0xdeadbeef,
    ];
    let pixels = device.create_buffer(BufferKind::Storage, &words)?;
    let target = device.create_texture(3, 2, crate::TextureFormat::Rgba8Unorm)?;
    device.0.execute(|_, _| {
        // SAFETY: this is the same stage normally used on the acquired image,
        // with a 3x2 RGBA8 attachment in its persistent GENERAL layout.
        unsafe {
            pipeline.draw_frame(
                &pixels,
                vk::Extent2D {
                    width: 3,
                    height: 2,
                },
                target.0.view,
                vk::ImageLayout::GENERAL,
            )
        }
    })?;
    assert_eq!(
        device.queue().read_texture(&target)?,
        words
            .into_iter()
            .take(6)
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn sampled_array_keeps_layer_mips_and_descriptor_alive() -> Result<()> {
    let device = match VulkanDevice::new_with_validation(AdapterPreference::Hardware) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    let source = r#"
        @group(0) @binding(0) var<storage, read_write> dst:array<u32>;
        @group(0) @binding(1) var tex:texture_2d_array<f32>;
        @group(0) @binding(2) var cc:sampler;
        @group(0) @binding(3) var rc:sampler;
        @group(0) @binding(4) var cr:sampler;
        @group(0) @binding(5) var rr:sampler;
        @compute @workgroup_size(1) fn probe() {
            let uv = vec2<f32>(0.5);
            dst[0] = pack4x8unorm(textureSampleLevel(tex,cc,uv,0,0.0));
            dst[1] = pack4x8unorm(textureSampleLevel(tex,rc,uv,0,1.0));
            dst[2] = pack4x8unorm(textureSampleLevel(tex,cr,uv,1,0.0));
            dst[3] = pack4x8unorm(textureSampleLevel(tex,rr,uv,1,1.0));
        }
    "#;
    let expected = [0xff030201_u32, 0xff0cff13, 0x8f705624, 0xff000000];
    let rgba = expected
        .into_iter()
        .zip([3, 1, 3, 1])
        .flat_map(|(pixel, n)| pixel.to_le_bytes().repeat(n))
        .collect();
    let images = crate::TextureArray {
        width: 3,
        height: 1,
        layers: 2,
        mip_levels: 2,
        rgba,
    };
    let pipeline = device.create_sampled_pipeline(crate::Shader::new(source, "probe"), &images)?;
    drop(images);
    let output = device.create_buffer(BufferKind::Storage, &[0; 4])?;
    let mut cmd = device.create_encoder();
    cmd.dispatch(&pipeline, &output, [1; 3])?;
    drop(pipeline);
    device.queue().submit(cmd)?;
    assert_eq!(device.queue().read_buffer(&output)?, expected);
    Ok(())
}

#[test]
fn hardware_path_requires_a_physical_device() {
    use ash::vk::PhysicalDeviceType as Kind;
    assert!(super::is_physical(Kind::DISCRETE_GPU));
    assert!(super::is_physical(Kind::INTEGRATED_GPU));
    for kind in [Kind::CPU, Kind::VIRTUAL_GPU, Kind::OTHER] {
        assert!(!super::is_physical(kind));
    }
}

#[test]
fn material_pipeline_reads_sixteen_distinct_image_sizes() -> Result<()> {
    let device = match VulkanDevice::new_with_validation(AdapterPreference::Hardware) {
        Err(RhiError::Unavailable(_)) => return Ok(()),
        result => result?,
    };
    let mut source =
        String::from("@group(0) @binding(0) var<storage,read_write> dst:array<u32>;\n");
    for index in 0..4 {
        source.push_str(&format!(
            "@group(0) @binding({}) var s{index}:sampler;\n",
            index + 2
        ));
    }
    let mut arrays = Vec::new();
    let mut samples = String::from("@compute @workgroup_size(1) fn probe(){\n");
    let mut expected = Vec::new();
    for (index, binding) in crate::MATERIAL_REGISTERS.into_iter().enumerate() {
        let pixel = 0xff012340_u32 + index as u32;
        expected.push(pixel);
        arrays.push(crate::TextureArray {
            width: index as u32 + 1,
            height: 1,
            layers: 1,
            mip_levels: 1,
            rgba: pixel.to_le_bytes().repeat(index + 1),
        });
        source.push_str(&format!(
            "@group(0) @binding({binding}) var t{index}:texture_2d_array<f32>;\n"
        ));
        samples.push_str(&format!(
            "dst[{index}] = pack4x8unorm(textureSampleLevel(t{index},s{},vec2<f32>(0.5),0,0.0));\n",
            index % 4
        ));
    }
    source.push_str(&samples);
    source.push('}');
    let pipeline =
        device.create_material_pipeline(crate::Shader::new(&source, "probe"), &arrays)?;
    let output =
        device.create_buffer(BufferKind::Storage, &[0; crate::MATERIAL_REGISTERS.len()])?;
    let mut cmd = device.create_encoder();
    cmd.dispatch(&pipeline, &output, [1; 3])?;
    device.queue().submit(cmd)?;
    assert_eq!(device.queue().read_buffer(&output)?, expected);
    Ok(())
}
