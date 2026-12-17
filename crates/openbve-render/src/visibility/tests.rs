use super::*;
use glam::Vec3A;
use openbve_math::{Classification, DepthMode, Frustum, Radians64, perspective_lh};
use openbve_rhi::{AdapterPreference, BufferKind, Queue, shader, vulkan};

fn candidate(min: [f32; 3], max: [f32; 3]) -> Candidate {
    let bounds = Aabb32 {
        min: min.into(),
        max: max.into(),
    };
    Candidate {
        current: bounds,
        previous: bounds,
        draw: IndexedIndirect {
            index_count: 9,
            instance_count: 3,
            first_index: 70000,
            base_vertex: -4,
            first_instance: 23,
        },
    }
}

#[test]
fn portable_compute_layout() -> Result<()> {
    for name in ["begin_early", "begin_late", "advance", "reduce", "cull"] {
        let output = shader::translate(WGSL, shader::Stage::Compute, name)?;
        assert!(!output.spirv.is_empty());
        assert!(!output.sm5.source.is_empty());
        assert!(!output.sm6.source.is_empty());
    }
    Ok(())
}

#[test]
fn rejects_invalid_extents_bounds_and_transforms() {
    let prepare_frame =
        |items: &[Candidate], size| prepare(items, Mat4::IDENTITY, Mat4::IDENTITY, size);
    assert!(prepare_frame(&[], [0, 5]).is_err());
    assert!(prepare_frame(&[], [16385, 1]).is_err());
    assert!(prepare_frame(&[candidate([1.; 3], [0.; 3])], [1; 2]).is_err());
    assert!(prepare_frame(&[candidate([f32::NAN; 3], [0.; 3])], [1; 2]).is_err());
    assert!(prepare(&[], Mat4::IDENTITY, Mat4::NAN, [1; 2]).is_err());
}

fn run<D: Device>(
    device: &D,
    culler: &Culler<D>,
    mut data: Vec<u32>,
    layout: &Layout,
) -> Result<Vec<u32>> {
    let sentinel = data.len();
    assert_eq!(data[0] as usize, sentinel);
    data.push(0x12345678);
    let storage = device.create_buffer(BufferKind::Storage, &data)?;
    let mut encoder = device.create_encoder();
    culler.early(&mut encoder, &storage, layout)?;
    culler.late(&mut encoder, &storage, layout)?;
    let queue = device.queue();
    queue.submit(encoder)?;
    let result = queue.read_buffer(&storage)?;
    assert_eq!(result[sentinel], 0x12345678);
    Ok(result)
}

// Compare the actual GPU pyramid against direct reductions from level zero.
// A non-power-of-two viewport spans several workgroups in both dimensions.
fn verify_pyramid<D: Device>(device: &D, culler: &Culler<D>) -> Result<()> {
    let item = candidate([-1., -1., 0.1], [1., 1., 0.2]);
    let (mut data, layout) = prepare(&[item], Mat4::IDENTITY, Mat4::IDENTITY, [53, 35])?;
    let start = layout.current_depth as usize;
    let mut offset = start + 53 * 35;
    for (i, depth) in data[start..offset].iter_mut().enumerate() {
        *depth = (((i * 397) % 503) as f32 / 503.0).to_bits();
    }
    let result = run(device, culler, data, &layout)?;
    let base = &result[start..offset];
    for scale in [2, 4, 8, 16, 32, 64] {
        for y in (0..35).step_by(scale) {
            for x in (0..53).step_by(scale) {
                let mut min = 1f32;
                for row in y..(y + scale).min(35) {
                    for col in x..(x + scale).min(53) {
                        min = min.min(f32::from_bits(base[row * 53 + col]));
                    }
                }
                assert_eq!(result[offset], min.to_bits(), "scale {scale} at {x},{y}");
                offset += 1;
            }
        }
    }
    assert_eq!(offset, layout.words as usize);
    Ok(())
}

fn verify<D: Device>(device: D) -> anyhow::Result<()> {
    let culler = Culler::new(&device)?;
    verify_pyramid(&device, &culler)?;
    // The top of a thin signal can emerge from behind a platform canopy
    // even if the previous frame occluded the whole post. Keep the one
    // newly visible texel through every reverse-Z reduction.
    let mast = candidate([-0.0003, -0.8, 0.02], [0.0003, 0.8, 0.021]);
    let (mut data, layout) = prepare(&[mast], Mat4::IDENTITY, Mat4::IDENTITY, [127, 65])?;
    let start = layout.current_depth as usize;
    data[layout.previous_depth as usize..start + 127 * 65].fill(0.7_f32.to_bits());
    data[start + 6 * 127 + 63] = 0;
    let result = run(&device, &culler, data, &layout)?;
    assert_eq!(result[layout.early_draws as usize + 1], 0);
    assert_eq!(result[layout.late_draws as usize + 1], 3);
    let mut items = [
        candidate([-1., 0.1, 0.2], [-0.6, 0.8, 0.3]), // fully occluded
        candidate([0.8, -1., 0.2], [1., -0.2, 0.3]),  // clear border in current
        candidate([-0.4, 0.1, 0.6], [-0.2, 0.8, 0.7]), // equal depth passes
        candidate([0.1, -0.4, 0.8], [0.2, 0.4, 0.9]), // in front
        candidate([1.1, 0., 0.8], [1.3, 0.2, 0.9]),   // outside right
        candidate([0.; 3], [0.2; 3]),                 // new to view
        candidate([0.; 3], [0.2; 3]),                 // previously in front
        candidate([1., 0., 0.8], [1.2, 0.5, 1.1]),    // touches right, crosses near
    ];
    items[5].previous = items[4].previous;
    items[6].previous = items[3].previous;
    let (mut data, layout) = prepare(&items, Mat4::IDENTITY, Mat4::IDENTITY, [17, 9])?;
    let last = layout.current_depth as usize + 17 * 9 - 1;
    data[layout.previous_depth as usize..last].fill(0.7_f32.to_bits());
    let result = run(&device, &culler, data, &layout)?;
    for (offset, counts) in [
        (layout.early_draws, [0, 0, 3, 3, 0, 3, 3, 3]),
        (layout.late_draws, [0, 3, 0, 0, 0, 0, 0, 0]),
    ] {
        for (i, instance_count) in counts.into_iter().enumerate() {
            let start = offset as usize + i * 5;
            let expected = IndexedIndirect {
                instance_count,
                ..items[i].draw
            };
            assert_eq!(result[start..start + 5], expected.words(), "candidate {i}");
        }
    }

    // A one-pixel hierarchy samples the base directly. Previous matrix
    // moves the object in front of the historical depth.
    let previous = Mat4::from_translation(glam::Vec3::Z * 0.6);
    let (mut data, layout) = prepare(&items[..1], Mat4::IDENTITY, previous, [1, 1])?;
    data[layout.previous_depth as usize] = 0.7_f32.to_bits();
    let result = run(&device, &culler, data, &layout)?;
    assert_eq!(result[layout.early_draws as usize + 1], 3);
    assert_eq!(result[layout.late_draws as usize + 1], 0);

    // Compare every clip plane against the independent CPU classifier.
    let matrix = perspective_lh(Radians64(1.1), 1.4, 0.1, 50., DepthMode::ReverseZ)?;
    let frustum = Frustum::from_view_projection(matrix)?;
    let mut boxes = vec![];
    for z in [-2., 0., 0.4, 2., 8., 51.] {
        for x in -5..=5 {
            for y in -5..=5 {
                let center = Vec3A::new(x as f32 * 0.97, y as f32 * 0.89, z);
                boxes.push(candidate(
                    (center - 0.25).to_array(),
                    (center + 0.25).to_array(),
                ));
            }
        }
    }
    let (data, layout) = prepare(&boxes, matrix, matrix, [1, 21])?;
    let result = run(&device, &culler, data, &layout)?;
    for (i, item) in boxes.iter().enumerate() {
        let visible = frustum.classify_aabb(item.current) != Classification::Outside;
        assert_eq!(
            result[layout.early_draws as usize + i * 5 + 1] != 0,
            visible,
            "{item:?}"
        );
        assert_eq!(result[layout.late_draws as usize + i * 5 + 1], 0);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn dx11_two_phase_visibility() -> anyhow::Result<()> {
    verify(openbve_rhi::dx11::Dx11Device::new(AdapterPreference::Warp)?)
}

#[cfg(windows)]
#[test]
fn dx12_two_phase_visibility() -> anyhow::Result<()> {
    verify(openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Auto)?)
}

#[test]
fn vulkan_two_phase_visibility() -> anyhow::Result<()> {
    match vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Err(RhiError::Unavailable(reason)) => {
            eprintln!("Skipping Vulkan visibility: {reason}");
            Ok(())
        }
        device => verify(device?),
    }
}
