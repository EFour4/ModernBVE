//! Trace real rays after releasing the source BLAS. This checks the packed
//! instance layout, transforms, masks, IDs and retained geometry together.
use crate::*;

fn scene<D: AccelerationDevice>(device: &D) -> Result<D::Tlas> {
    let blas = device.build_blas(&[[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]], &[0, 1, 2])?;
    device.build_tlas(
        &[(8., 2, 0x123456), (2., 1, 0xfffffe)].map(|(z, mask, id)| Instance {
            blas: &blas,
            transform: [[1., 0., 0., 4.], [0., 1., 0., 0.], [0., 0., 1., z]],
            mask,
            id,
        }),
    )
}

const EXPECTED: [u32; 4] = [0xfffffe, 2.0_f32.to_bits(), 0x123456, u32::MAX];

#[test]
fn vulkan_inline_query() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use naga::{
        back::spv,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/inline_query.wgsl"
    ));
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let info = Validator::new(
        ValidationFlags::all(),
        Capabilities::default() | Capabilities::RAY_QUERY,
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(source))?;
    let mut options = spv::Options {
        lang_version: (1, 5),
        flags: spv::WriterFlags::empty(),
        fake_missing_bindings: false,
        ..Default::default()
    };
    for group in [0, 1] {
        options.binding_map.insert(
            naga::ResourceBinding { group, binding: 0 },
            spv::BindingInfo {
                descriptor_set: group,
                binding: 0,
                binding_array_size: None,
            },
        );
    }
    let shader = spv::write_vec(&module, &info, &options, None)?;
    let device = match vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(reason)) => {
            eprintln!("Skipping Vulkan ray queries: {reason}");
            return Ok(());
        }
        result => result?,
    };
    if device.capabilities().ray_tracing == RayTracingTier::InlineRayQuery {
        assert_eq!(device.probe(&scene(&device)?, &shader)?, EXPECTED);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn dxr_inline_query() -> Result<()> {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/inline_query.hlsl"
    ));
    let dxc = shader::find_dxc().ok_or(RhiError::Driver("missing DXC"))?;
    let shader = shader::Hlsl {
        source: source.into(),
        entry: "probe".into(),
    }
    .compile_dxil(&dxc, shader::Stage::Compute)?;
    for adapter in [AdapterPreference::Auto, AdapterPreference::Warp] {
        let device = dx12::Dx12Device::new(adapter)?;
        let caps = device.capabilities();
        if caps.ray_tracing == RayTracingTier::InlineRayQuery && caps.bindless {
            assert_eq!(
                device.probe(&scene(&device)?, &shader)?,
                EXPECTED,
                "{adapter:?}"
            );
            // Different Z coordinates in one shared allocation catch accidental
            // reuse of the first BLAS address for the second TLAS instance.
            let triangles = [8., 2.].map(|z| [[-1., -1., z], [1., -1., z], [0., 1., z]]);
            let batch = device.enqueue_batch(&triangles.each_ref().map(|vertices| BlasInput {
                vertices,
                indices: &[0, 1, 2],
                opaque: true,
            }))?;
            let scene = device.build_tlas(&[(0, 2, 0x123456), (1, 1, 0xfffffe)].map(
                |(index, mask, id)| Instance {
                    blas: &batch[index],
                    transform: [[1., 0., 0., 4.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
                    mask,
                    id,
                },
            ))?;
            drop(batch);
            assert_eq!(device.probe(&scene, &shader)?, EXPECTED, "{adapter:?}");
        }
    }
    Ok(())
}
