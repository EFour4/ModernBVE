//! Headless tests through the public RHI. A missing Vulkan ICD is optional,
//! but a failure after device creation is always a test failure.
#![forbid(unsafe_code)]

use openbve_rhi::*;

fn repeated_dispatch<D: Device>(device: &D) -> Result<()> {
    assert!(device.capabilities().compute);
    let shader = Shader::new(
        r#"
        @group(0) @binding(0) var<storage, read_write> data: array<u32>;
        @compute @workgroup_size(8)
        fn update(@builtin(global_invocation_id) id: vec3<u32>) {
            let i = id.x + 24u * id.y;
            data[i] = data[i] * 3u + i;
        }
        "#,
        "update",
    );
    let pipeline = device.create_compute_pipeline(shader)?;
    // Leave a sentinel just beyond the 24 x 2 dispatch.
    let mut words: Vec<u32> = (0..49).map(|i| 100 - i).collect();
    let buffer = device.create_buffer(BufferKind::Storage, &words)?;
    let mut encoder = device.create_encoder();
    for _ in 0..2 {
        encoder.dispatch(&pipeline, &buffer, [3, 2, 1])?;
        for (i, word) in words.iter_mut().take(48).enumerate() {
            *word = *word * 3 + i as u32;
        }
    }
    let queue = device.queue();
    queue.submit(encoder)?;
    assert_eq!(queue.read_buffer(&buffer)?, words);
    Ok(())
}

fn indirect_reverse_z<D: Device>(device: &D) -> Result<()> {
    assert!(device.capabilities().indexed_indirect);
    // LibRender2/openGL/IndexBufferObject.cs: IndexBufferObjectUI.DrawInstanced
    // uses uint indices and an element offset. Encode each draw ID above bit 15.
    let indices: Vec<u32> = (1..=6)
        .flat_map(|draw| [0, 1, 2, 2, 1, 3].map(|corner| draw << 16 | corner))
        .collect();
    let index = device.create_buffer(BufferKind::Index, &indices)?;
    let args = device.create_buffer(BufferKind::Indirect, &[0; 6 * IndexedIndirect::WORDS])?;
    let prepare = device.create_compute_pipeline(Shader::new(
        r#"
        @group(0) @binding(0) var<storage, read_write> args: array<u32>;
        @compute @workgroup_size(1)
        fn prepare(@builtin(global_invocation_id) id: vec3<u32>) {
            let offset = id.x * 5u;
            args[offset] = 6u;
            args[offset + 1u] = select(1u, id.x + 2u, id.x < 2u);
            args[offset + 2u] = id.x * 6u;
        }
        "#,
        "prepare",
    ))?;
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/reverse_z.wgsl"
    ));
    let raster =
        device.create_render_pipeline(Shader::new(source, "vs"), Shader::new(source, "fs"))?;
    // A row is 180 bytes. Staging pitch may include padding on either surface.
    let color = device.create_texture(45, 7, TextureFormat::Rgba8Unorm)?;
    let depth = device.create_texture(45, 7, TextureFormat::Depth32Float)?;
    let mut encoder = device.create_encoder();
    encoder.dispatch(&prepare, &args, [6, 1, 1])?;
    encoder.draw_indexed_indirect(&raster, &color, &depth, &index, &args)?;
    let queue = device.queue();
    queue.submit(encoder)?;
    let expected_records: Vec<u32> = [2, 3, 1, 1, 1, 1]
        .into_iter()
        .enumerate()
        .flat_map(|(i, instance_count)| {
            IndexedIndirect {
                index_count: 6,
                instance_count,
                first_index: i as u32 * 6,
                base_vertex: 0,
                first_instance: 0,
            }
            .words()
        })
        .collect();
    assert_eq!(queue.read_buffer(&args)?, expected_records);
    let pixels = queue.read_texture(&color)?;
    let depths = queue.read_texture(&depth)?;
    assert_eq!(pixels.len(), 45 * 7 * 4);
    assert_eq!(depths.len(), pixels.len());

    // BaseRenderer.cs selects LEQUAL. Reversing Z preserves equal-depth
    // replacement (Studio renderer.rs uses GreaterEqual with a 0.0 clear).
    let bands: [([u8; 4], f32); 5] = [
        ([255, 0, 0, 255], 1.0),   // near wins over later far
        ([0, 0, 255, 255], 1.0),   // equal depth replaces near
        ([0, 255, 0, 255], 0.25),  // third instance of the far draw
        ([255, 0, 255, 255], 0.0), // far plane passes at clear depth
        ([0; 4], 0.0),             // out-of-range draws leave the clear values
    ];
    for (i, (rgba, z)) in pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(depths.as_chunks::<4>().0)
        .enumerate()
    {
        let (expected_color, expected_depth) = bands[(i % 45) / 9];
        assert_eq!(*rgba, expected_color, "color at pixel {i}");
        assert_eq!(*z, expected_depth.to_le_bytes(), "depth at pixel {i}");
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn warp_compute_and_readback() -> Result<()> {
    let device = dx11::Dx11Device::new(AdapterPreference::Warp)?;
    assert_eq!(device.capabilities().adapter, Adapter::Warp);
    repeated_dispatch(&device)
}

#[cfg(windows)]
#[test]
fn warp_gpu_indirect_color_and_reverse_z_readback() -> Result<()> {
    let device = dx11::Dx11Device::new(AdapterPreference::Warp)?;
    assert_eq!(
        device.capabilities().ray_tracing,
        RayTracingTier::Unsupported
    );
    indirect_reverse_z(&device)
}

#[cfg(windows)]
#[test]
fn default_dx11_adapter_conforms() -> Result<()> {
    let device = dx11::Dx11Device::new(AdapterPreference::Auto)?;
    eprintln!("Automatic selection: {:?}", device.capabilities());
    assert_eq!(
        device.capabilities().ray_tracing,
        RayTracingTier::Unsupported
    );
    repeated_dispatch(&device)?;
    indirect_reverse_z(&device)
}

#[cfg(windows)]
#[test]
fn batch_order_signed_base_and_command_lifetime() -> Result<()> {
    retained_batch(dx11::Dx11Device::new(AdapterPreference::Warp)?)
}

fn retained_batch<D: Device>(device: D) -> Result<()> {
    let queue = device.queue();
    let mut encoder = device.create_encoder();
    let color = device.create_texture(3, 1, TextureFormat::Rgba8Unorm)?;
    {
        let draws = [
            IndexedIndirect {
                index_count: 3,
                instance_count: 1,
                first_index: 3,
                base_vertex: -7,
                first_instance: 0,
            },
            IndexedIndirect {
                index_count: 3,
                instance_count: 1,
                first_index: 0,
                base_vertex: 3,
                first_instance: 0,
            },
        ];
        let batch = device.create_indirect_batch(&draws)?;
        assert_eq!(
            queue.read_buffer(&batch)?,
            [3, 1, 3, (-7_i32) as u32, 0, 3, 1, 0, 3, 0]
        );
        let index = device.create_buffer(BufferKind::Index, &[0, 1, 2, 7, 8, 9])?;
        let depth = device.create_texture(3, 1, TextureFormat::Depth32Float)?;
        let source = "
            @vertex fn vs(@builtin(vertex_index) v: u32) -> @builtin(position) vec4f {
                let i = v % 3u;
                return vec4f(select(-1.0, 3.0, i == 1u), select(-1.0, 3.0, i == 2u),
                    select(0.75, 0.25, v >= 3u), 1.0);
            }
            @fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
                return vec4f(select(0.0, 1.0, pos.z > 0.5), 0.0, 0.0, 1.0);
            }";
        let pipeline =
            device.create_render_pipeline(Shader::new(source, "vs"), Shader::new(source, "fs"))?;
        encoder.draw_indexed_indirect(&pipeline, &color, &depth, &index, &batch)?;
    }
    drop(device);
    queue.submit(encoder)?;
    assert_eq!(queue.read_texture(&color)?, [255, 0, 0, 255].repeat(3));
    Ok(())
}

#[cfg(windows)]
#[test]
fn rejects_foreign_devices_and_invalid_commands_before_submission() -> Result<()> {
    let device = dx11::Dx11Device::new(AdapterPreference::Warp)?;
    let other = dx11::Dx11Device::new(AdapterPreference::Warp)?;
    invalid_commands(&device, &other)
}

fn invalid_commands<D: Device>(device: &D, other: &D) -> Result<()> {
    let buffer = device.create_buffer(BufferKind::Storage, &[10])?;
    let source = "
        @group(0) @binding(0) var<storage, read_write> a: array<u32>;
        @compute @workgroup_size(1) fn cs() { a[0] += 1u; }";
    let pipeline = device.create_compute_pipeline(Shader::new(source, "cs"))?;
    assert!(matches!(
        device.create_compute_pipeline(Shader::new(
            &source.replace("binding(0)", "binding(1)"),
            "cs"
        )),
        Err(RhiError::Invalid(_))
    ));
    assert!(matches!(
        device.create_buffer(BufferKind::Indirect, &[1, 2, 3]),
        Err(RhiError::Invalid(_))
    ));
    assert!(matches!(
        device.create_texture(0, 1, TextureFormat::Depth32Float),
        Err(RhiError::Invalid(_))
    ));
    assert!(matches!(
        other.queue().read_buffer(&buffer),
        Err(RhiError::WrongDevice)
    ));
    let mut encoder = device.create_encoder();
    let foreign = other.create_buffer(BufferKind::Storage, &[0])?;
    let indices = device.create_buffer(BufferKind::Index, &[2, 3, 4])?;
    assert!(matches!(
        encoder.copy_words(&buffer, 0, &foreign, 0, 1),
        Err(RhiError::WrongDevice)
    ));
    assert!(encoder.copy_words(&buffer, 0, &buffer, 0, 1).is_err());
    assert!(encoder.copy_words(&indices, 0, &buffer, 0, 0).is_err());
    assert!(
        encoder
            .copy_words(&indices, u32::MAX, &buffer, 0, 1)
            .is_err()
    );
    assert!(encoder.copy_words(&buffer, 0, &indices, 3, 1).is_err());
    // The command stream owns the temporary UAV. Check non-zero offsets,
    // its copy-to-compute-to-copy transitions, and both untouched guards.
    let mut copy = device.create_encoder();
    let tmp = device.create_buffer(BufferKind::Storage, &[0])?;
    copy.copy_words(&indices, 2, &tmp, 0, 1)?;
    copy.dispatch(&pipeline, &tmp, [1; 3])?;
    copy.copy_words(&tmp, 0, &indices, 1, 1)?;
    drop(tmp);
    device.queue().submit(copy)?;
    assert_eq!(device.queue().read_buffer(&indices)?, [2, 5, 4]);
    assert!(matches!(
        encoder.dispatch(&pipeline, &foreign, [1; 3]),
        Err(RhiError::WrongDevice)
    ));
    assert!(matches!(
        encoder.dispatch(&pipeline, &buffer, [65536, 1, 1]),
        Err(RhiError::Invalid(_))
    ));
    encoder.dispatch(&pipeline, &buffer, [1; 3])?;
    assert!(matches!(
        other.queue().submit(encoder),
        Err(RhiError::WrongDevice)
    ));
    assert_eq!(device.queue().read_buffer(&buffer)?, [10]);
    Ok(())
}

// Reuse all attachments after readback to exercise cross-submission barriers.
// The GPU changes the draw count through 0, 1 and over-capacity. A two-row
// color split distinguishes top-to-bottom readback from an inverted viewport.
fn counted_draws<D: Device>(device: &D) -> Result<()>
where
    D::Encoder: CountedEncoder<D>,
{
    let count = device.create_buffer(BufferKind::Storage, &[u32::MAX, 99])?;
    let update = device.create_compute_pipeline(Shader::new(
        "
        @group(0) @binding(0) var<storage,read_write> data: array<u32>;
        @compute @workgroup_size(1) fn increment() {
            data[0] = select(data[0] + 1u, 9u, data[0] == 1u);
        }",
        "increment",
    ))?;
    let shader = "
        @vertex fn vertex(@builtin(vertex_index) id: u32, @builtin(instance_index) instance: u32)
            -> @builtin(position) vec4f {
            let i = id % 3u;
            return vec4f(select(-1.0, 3.0, i == 1u), select(-1.0, 3.0, i == 2u),
                select(0.25, 0.75, id >= 3u && instance == 2u), 1.0);
        }
        @fragment fn fragment(@builtin(position) p: vec4f) -> @location(0) vec4f {
            return vec4f(select(0.0, 1.0, p.y < 1.0), select(0.0, 1.0, p.z > 0.5), 0.0, 1.0);
        }";
    let pipeline = device.create_render_pipeline(
        Shader::new(shader, "vertex"),
        Shader::new(shader, "fragment"),
    )?;
    let indices = device.create_buffer(BufferKind::Index, &[1, 2, 3])?;
    let args = device.create_indirect_batch(&[-1, 2].map(|base_vertex| IndexedIndirect {
        index_count: 3,
        instance_count: 1,
        first_index: 0,
        base_vertex,
        first_instance: 2,
    }))?;
    let color = device.create_texture(1, 2, TextureFormat::Rgba8Unorm)?;
    let depth = device.create_texture(1, 2, TextureFormat::Depth32Float)?;
    let queue = device.queue();
    for (records, z, rgba) in [
        (0, 0.0_f32, [0; 8]),
        (1, 0.25, [255, 0, 0, 255, 0, 0, 0, 255]),
        (9, 0.75, [255, 255, 0, 255, 0, 255, 0, 255]),
    ] {
        let mut encoder = device.create_encoder();
        assert!(matches!(
            encoder
                .draw_indexed_indirect_count(&pipeline, &color, &depth, &indices, &args, &indices),
            Err(RhiError::Invalid(_))
        ));
        encoder.dispatch(&update, &count, [1; 3])?;
        encoder.draw_indexed_indirect_count(&pipeline, &color, &depth, &indices, &args, &count)?;
        queue.submit(encoder)?;
        assert_eq!(queue.read_buffer(&count)?, [records, 99]);
        assert_eq!(queue.read_texture(&color)?, rgba);
        assert_eq!(queue.read_texture(&depth)?, z.to_le_bytes().repeat(2));
    }
    Ok(())
}

fn acceleration_structures<D: AccelerationDevice>(device: &D, other: &D) -> Result<()> {
    let vertices = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
    let triangle = [0, 1, 2];
    if device.capabilities().ray_tracing == RayTracingTier::Unsupported {
        assert!(matches!(
            device.build_blas(&vertices, &triangle),
            Err(RhiError::UnsupportedRayTracing)
        ));
        return Ok(());
    }
    for invalid in [&[][..], &[0, 1], &[0, 1, 3]] {
        assert!(matches!(
            device.build_blas(&vertices, invalid),
            Err(RhiError::Invalid(_))
        ));
    }
    let blas = device.build_blas(&vertices, &triangle)?;
    let mut instance = Instance {
        blas: &blas,
        transform: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 2.]],
        id: 0x100_0000,
        mask: 255,
    };
    assert!(matches!(
        device.build_tlas(std::slice::from_ref(&instance)),
        Err(RhiError::Invalid(_))
    ));
    instance.id = 0xff_ffff;
    assert!(matches!(
        other.build_tlas(std::slice::from_ref(&instance)),
        Err(RhiError::WrongDevice)
    ));
    let second = Instance {
        transform: [[-1., 0., 0., 4.], [0., 1., 0., 0.], [0., 0., 1., 8.]],
        id: 2,
        mask: 1,
        ..instance
    };
    let tlas = device.build_tlas(&[instance, second])?;
    drop(blas);
    drop(tlas);
    Ok(())
}

fn modern<D: AccelerationDevice>(device: D, other: D) -> Result<()>
where
    D::Encoder: CountedEncoder<D>,
{
    eprintln!(
        "{}: {:?}",
        std::any::type_name::<D>(),
        device.capabilities()
    );
    invalid_commands(&device, &other)?;
    repeated_dispatch(&device)?;
    indirect_reverse_z(&device)?;
    counted_draws(&device)?;
    acceleration_structures(&device, &other)?;
    retained_batch(device)
}

#[cfg(windows)]
#[test]
fn dx12_auto_conforms() -> Result<()> {
    use dx12::Dx12Device;
    modern(
        Dx12Device::new(AdapterPreference::Auto)?,
        Dx12Device::new(AdapterPreference::Auto)?,
    )
}

#[cfg(windows)]
#[test]
fn dx12_warp_conforms() -> Result<()> {
    use dx12::Dx12Device;
    let device = Dx12Device::new(AdapterPreference::Warp)?;
    assert_eq!(device.capabilities().adapter, Adapter::Warp);
    modern(device, Dx12Device::new(AdapterPreference::Warp)?)
}

#[test]
fn vulkan_conforms() -> Result<()> {
    use vulkan::VulkanDevice;
    let device = match VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(reason)) => {
            eprintln!("Skipping Vulkan conformance: {reason}");
            return Ok(());
        }
        result => result?,
    };
    assert_eq!(device.capabilities().feature_level, FeatureLevel::Vulkan13);
    modern(device, VulkanDevice::new(AdapterPreference::Auto)?)
}
