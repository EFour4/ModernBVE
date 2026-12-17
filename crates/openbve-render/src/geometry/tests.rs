use super::*;
use glam::{DVec3, Vec2};
use openbve_formats::{MaterialBatch, MeshVertex};
use openbve_math::{CubicSpline, FloatingOrigin, TrackDistance, WorldPos64};
use openbve_rhi::{AdapterPreference, Queue};

fn triangle() -> StaticMesh32 {
    StaticMesh32 {
        vertices: [DVec3::X, DVec3::Y, DVec3::ZERO]
            .map(|position| MeshVertex {
                position,
                ..Default::default()
            })
            .to_vec(),
        indices: vec![2, 0, 1],
        ..Default::default()
    }
}

#[test]
fn streamed_mesh_keeps_every_triangle_and_material_boundary() -> anyhow::Result<()> {
    let mut mesh = triangle();
    mesh.indices = mesh.indices.repeat(4);
    mesh.batches = (0..4)
        .map(|i| MaterialBatch {
            first_index: i * 3,
            index_count: 3,
            double_sided: i == 3,
            ..Default::default()
        })
        .collect();
    mesh.batches[2].material.color[3] = 128;
    let mut atlas = MeshAtlas::default();
    let groups = atlas.insert_full_detail(&mesh)?;
    assert_eq!(
        groups.iter().map(|b| b.source_batch).collect::<Vec<_>>(),
        [0, 2, 3]
    );
    assert_eq!(groups[0].lods[0].index_count, 6);
    assert_eq!(atlas.indices().len(), mesh.indices.len());
    assert!(groups[2].double_sided);
    Ok(())
}

#[test]
fn csharp_draw_offsets_instancing_and_face_flags() -> anyhow::Result<()> {
    // LibRender2/BaseRenderer.cs 2270-2306 and IndexBufferObject.cs 153-155.
    let mut atlas = MeshAtlas::default();
    atlas.insert(&triangle())?;
    let mut mesh = triangle();
    mesh.indices.extend([2, 1, 0]);
    mesh.batches = [false, true]
        .into_iter()
        .enumerate()
        .map(|(i, double_sided)| MaterialBatch {
            first_index: i as u32 * 3,
            index_count: 3,
            double_sided,
            ..Default::default()
        })
        .collect();
    let batches = atlas.insert(&mesh)?;
    assert_eq!(batches.len(), 2);
    assert!(!batches[0].double_sided);
    assert!(batches[1].double_sided);
    assert_eq!(batches[1].source_batch, 1);
    assert_eq!(batches[1].lods[0].draw(4, 8).words(), [3, 8, 6, 0, 4]);
    assert_eq!(atlas.indices(), &[0, 1, 2, 3, 4, 5, 3, 5, 4]);
    let v = atlas.vertex_words();
    assert_eq!(v[0..3], [0; 3]);
    assert_eq!(v[VERTEX_WORDS], 1.0f32.to_bits());
    assert_eq!(v[VERTEX_WORDS * 2 + 1], 1.0f32.to_bits());
    mesh.indices[5] = 3;
    assert!(atlas.insert(&mesh).is_err());
    assert_eq!(atlas.indices().len(), 9);
    Ok(())
}

fn run(kind: RepeatKind) -> SplineRun {
    let start = DVec3::new(150_000.125, 2., 150_000.5);
    SplineRun {
        path: CubicSpline {
            start: WorldPos64(start),
            end: WorldPos64(start + DVec3::new(10., 1., 40.)),
            start_tangent: DVec3::Z,
            end_tangent: DVec3::new(0.5, 0., 1.),
            span: TrackDistance(40.),
        },
        kind,
        offset: Vec2::new(1., 3.),
        first: TrackDistance(0.),
        spacing: TrackDistance(0.5),
        count: 80,
    }
}
fn origin() -> FloatingOrigin {
    FloatingOrigin::new(WorldPos64(DVec3::new(150_000., 0., 150_000.)))
}

#[test]
fn rail_frame_and_continuous_wire() -> anyhow::Result<()> {
    // CsvRwRouteParser.ApplyRouteData.cs 785-788, 836 and 876.
    let points = run(RepeatKind::Pole).transforms(origin())?;
    assert_eq!(
        points[0].transform_point3(Vec3::ZERO),
        Vec3::new(1.125, 5., 0.5)
    );
    let pose = points[35];
    let z = pose.z_axis.truncate();
    let x = Vec3::new(z.z, 0., -z.x).normalize();
    assert!(pose.x_axis.truncate().abs_diff_eq(x, 1e-6));
    assert!(pose.y_axis.truncate().abs_diff_eq(z.cross(x), 1e-6));
    let wire = run(RepeatKind::Catenary).transforms(origin())?;
    for pair in wire.windows(2) {
        let end = pair[0].transform_point3(Vec3::Z * 0.5);
        assert!(end.abs_diff_eq(pair[1].w_axis.truncate(), 1e-5));
    }
    let mut invalid = run(RepeatKind::Ballast);
    invalid.count += 1;
    assert!(invalid.transforms(origin()).is_err());
    Ok(())
}

fn gpu<D: Device>(device: D) -> anyhow::Result<()> {
    let mut atlas = MeshAtlas::default();
    atlas.insert(&triangle())?;
    let uploaded = atlas.upload(&device)?;
    let queue = device.queue();
    assert_eq!(queue.read_buffer(&uploaded.vertices)?, atlas.vertex_words());
    assert_eq!(queue.read_buffer(&uploaded.indices)?, atlas.indices());
    let runs = [
        RepeatKind::Rail,
        RepeatKind::Sleeper,
        RepeatKind::Ballast,
        RepeatKind::Pole,
        RepeatKind::Catenary,
    ]
    .map(run);
    let pipeline = SplinePipeline::<D>::new(&device)?;
    let mut encoder = device.create_encoder();
    let transforms = pipeline.dispatch(&device, &mut encoder, origin(), &runs)?;
    queue.submit(encoder)?;
    let words = queue.read_buffer(&transforms)?;
    let mut actual = words.into_iter().map(f32::from_bits);
    for run in runs {
        for matrix in run.transforms(origin())? {
            for expected in matrix.to_cols_array() {
                let value = actual
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("missing matrix"))?;
                assert!((value - expected).abs() < 4e-5, "{value} != {expected}");
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn dx11_warp_atlas_and_spline() -> anyhow::Result<()> {
    gpu(openbve_rhi::dx11::Dx11Device::new(AdapterPreference::Warp)?)
}
#[cfg(windows)]
#[test]
fn dx12_warp_atlas_and_spline() -> anyhow::Result<()> {
    gpu(openbve_rhi::dx12::Dx12Device::new(AdapterPreference::Warp)?)
}
#[test]
fn vulkan_atlas_and_spline() -> anyhow::Result<()> {
    match openbve_rhi::vulkan::VulkanDevice::new(AdapterPreference::Auto) {
        Err(openbve_rhi::RhiError::Unavailable(_)) => Ok(()),
        result => gpu(result?),
    }
}

#[test]
fn cache_reorder_lod_and_meshlet_bounds() -> anyhow::Result<()> {
    let mut mesh = StaticMesh32::default();
    const N: u32 = 17;
    for z in 0..N {
        for x in 0..N {
            mesh.vertices.push(MeshVertex {
                position: DVec3::new(x as f64, 0., z as f64),
                ..Default::default()
            });
        }
    }
    // Separate the two halves of every quad and interleave distant rows.
    for side in 0..2 {
        for j in 0..(N - 1).pow(2) {
            let cell = (j * 67) % (N - 1).pow(2);
            let i = cell / (N - 1) * N + cell % (N - 1);
            mesh.indices.extend(if side == 0 {
                [i, i + N, i + 1]
            } else {
                [i + 1, i + N, i + N + 1]
            });
        }
    }
    let mut atlas = MeshAtlas::default();
    let batches = atlas.insert(&mesh)?;
    let lods = &batches[0].lods;
    assert_eq!(lods.len(), 3);
    assert_eq!(lods[0].index_count as usize, mesh.indices.len());
    assert!(
        lods.windows(2)
            .all(|pair| pair[1].index_count < pair[0].index_count)
    );
    assert!(lods[0].meshlets.len() > 1);
    let misses_before = optimize::misses(mesh.indices.as_chunks::<3>().0);
    let misses_after = optimize::misses(atlas.indices()[..mesh.indices.len()].as_chunks::<3>().0);
    assert!(
        misses_after * 2 < misses_before,
        "{misses_before} -> {misses_after}"
    );
    let mut cursor = 0;
    for lod in lods {
        assert_eq!(lod.first_index, cursor);
        let mut area = 0.;
        for meshlet in &lod.meshlets {
            assert_eq!(meshlet.first_index, cursor);
            cursor += meshlet.index_count;
            assert!(meshlet.index_count as usize <= 3 * MAX_MESHLET_TRIANGLES);
            let vertices = &atlas.indices()[meshlet.first_index as usize..cursor as usize];
            let count = vertices
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len();
            assert_eq!(count, meshlet.vertex_count as usize);
            assert!(count <= MAX_MESHLET_VERTICES);
            for face in vertices.as_chunks::<3>().0 {
                let [a, b, c] = face.map(|id| {
                    let i = id as usize * VERTEX_WORDS;
                    let p = Vec3::new(
                        f32::from_bits(atlas.vertices[i]),
                        0.,
                        f32::from_bits(atlas.vertices[i + 2]),
                    );
                    assert!(p.cmpge(meshlet.min).all() && p.cmple(meshlet.max).all());
                    p
                });
                let twice = (b - a).cross(c - a).y;
                assert!(twice > 0.);
                area += twice * 0.5;
            }
        }
        assert_eq!(cursor, lod.first_index + lod.index_count);
        assert_eq!(area, 256.);
    }
    assert_eq!(cursor as usize, atlas.indices.len());
    Ok(())
}

#[test]
fn no_truncation_beyond_u16() -> anyhow::Result<()> {
    let mut mesh = StaticMesh32::default();
    for i in 0..70002 {
        mesh.vertices.push(MeshVertex {
            position: DVec3::new(i as f64, (i % 2) as f64, 0.),
            ..Default::default()
        });
        mesh.indices.push(i);
    }
    let mut atlas = MeshAtlas::default();
    let batches = atlas.insert(&mesh)?;
    assert_eq!(batches[0].lods[0].index_count, 70002);
    assert_eq!(atlas.indices(), mesh.indices);
    Ok(())
}

#[test]
fn weld_respects_uv_normals_lightmap_and_color() -> anyhow::Result<()> {
    let mut atlas = MeshAtlas::default();
    atlas.insert(&triangle())?;
    let mut mesh = triangle();
    let original = mesh.vertices[2];
    for vertex in [
        original,
        MeshVertex {
            uv: glam::DVec2::ONE,
            ..original
        },
        MeshVertex {
            normal: DVec3::Y,
            ..original
        },
        MeshVertex {
            light_uv: Some(glam::DVec2::ONE),
            ..original
        },
        MeshVertex {
            color: Some([1., 0., 0., 0.5]),
            ..original
        },
    ] {
        mesh.indices.extend([mesh.vertices.len() as u32, 0, 1]);
        mesh.vertices.push(vertex);
    }
    atlas.insert(&mesh)?;
    assert_eq!(atlas.vertices.len(), 10 * VERTEX_WORDS);
    let uv = atlas.light_uv.as_deref().unwrap_or_default();
    assert_eq!(uv.len(), 20);
    assert!(uv[..6].iter().all(|&v| v == 0));
    assert_eq!(uv.iter().filter(|&&v| v == 1.0f32.to_bits()).count(), 2);
    assert!(
        atlas
            .vertices
            .contains(&u32::from_le_bytes([255, 0, 0, 128]))
    );
    Ok(())
}

#[test]
fn protect_tetrahedron_and_nonmanifold_point_contact() -> anyhow::Result<()> {
    let mut mesh = StaticMesh32 {
        vertices: [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z]
            .map(|position| MeshVertex {
                position,
                ..Default::default()
            })
            .to_vec(),
        indices: vec![0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3],
        ..Default::default()
    };
    let mut atlas = MeshAtlas::default();
    let batches = atlas.insert(&mesh)?;
    assert_eq!(batches[0].lods.len(), 1);
    mesh.vertices.extend(
        [DVec3::NEG_X, DVec3::NEG_Y, DVec3::NEG_Z].map(|position| MeshVertex {
            position,
            ..Default::default()
        }),
    );
    // Two open triangular fans touch only at the origin.
    mesh.indices = vec![0, 2, 1, 0, 1, 3, 0, 3, 2, 0, 4, 5, 0, 6, 4, 0, 5, 6];
    let batches = atlas.insert(&mesh)?;
    assert_eq!(batches[0].lods.len(), 1);
    Ok(())
}
