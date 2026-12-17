//! Immutable GPU geometry pages and spline instancing.
//!
//! Vertex fields and per-face draw keys adapt Studio's bve-editor/src/meshdata.rs
//! (LICENSE-Studio-MIT). Keep the simulator's +Z and original winding since our
//! projection is left-handed. Material and controller identity stay with the
//! source batches, including Face2 culling overrides (BaseRenderer.cs 1602).
mod optimize;
mod spline;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use glam::Vec3;
use openbve_formats::{MeshVertex, StaticMesh32};
use openbve_rhi::{BufferKind, Device, IndexedIndirect, RhiError};
pub use spline::*;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GeometryError {
    #[error("expected finite local vertices and complete, in-range triangle batches")]
    InvalidMesh,
    #[error("geometry exceeds GPU address or dispatch limits")]
    Capacity,
    #[error(
        "spline instance requires finite offsets, a positive step, and a nonvertical track frame"
    )]
    InvalidRun,
    #[error(transparent)]
    Spline(#[from] openbve_math::SplineError),
    #[error(transparent)]
    Device(#[from] RhiError),
}

pub const VERTEX_WORDS: usize = 9;
pub const MAX_MESHLET_VERTICES: usize = 64;
pub const MAX_MESHLET_TRIANGLES: usize = 126;

#[derive(Debug, Clone)]
pub struct Meshlet {
    pub first_index: u32,
    pub index_count: u32,
    pub vertex_count: u32,
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Debug)]
pub struct Lod {
    pub first_index: u32,
    pub index_count: u32,
    pub meshlets: Vec<Meshlet>,
}

impl Lod {
    /// LibRender2/openGL/IndexBufferObject.cs uses element offsets and uint indices.
    pub fn draw(&self, first_instance: u32, instance_count: u32) -> IndexedIndirect {
        IndexedIndirect {
            index_count: self.index_count,
            instance_count,
            first_index: self.first_index,
            base_vertex: 0,
            first_instance,
        }
    }
}

#[derive(Debug)]
pub struct Batch {
    /// Index into the source mesh's material batches, or zero for bare triangles.
    pub source_batch: usize,
    pub double_sided: bool,
    /// Finest first. A level is omitted if no safe reduction was possible.
    pub lods: Vec<Lod>,
}

/// Build once per route page. All material batches and LODs share the same
/// global vertex IDs, without an instance-dependent base vertex.
#[derive(Default, Clone)]
pub struct MeshAtlas {
    vertices: Vec<u32>,
    indices: Vec<u32>,
    pub(crate) light_uv: Option<Vec<u32>>,
}

/// Retain for the lifetime of a loaded page. No per-frame geometry uploads.
pub struct GpuAtlas<D: Device> {
    pub vertices: D::Buffer,
    pub indices: D::Buffer,
    /// Optional lightmap UV pairs, indexed with the same global vertex IDs.
    pub light_uv: Option<D::Buffer>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Packed {
    words: [u32; VERTEX_WORDS],
    light_uv: Option<[u32; 2]>,
}

impl Packed {
    fn new(vertex: &MeshVertex) -> Result<Self, GeometryError> {
        let position = vertex.position.as_vec3();
        let normal = vertex.normal.as_vec3();
        let uv = vertex.uv.as_vec2();
        let light = vertex.light_uv.map(|uv| uv.as_vec2());
        let color = vertex.color.unwrap_or([1.; 4]);
        if !position.is_finite()
            || !normal.is_finite()
            || !uv.is_finite()
            || light.is_some_and(|v| !v.is_finite())
            || color.iter().any(|c| !c.is_finite())
        {
            return Err(GeometryError::InvalidMesh);
        }
        let [x, y, z] = position.to_array().map(f32::to_bits);
        let [nx, ny, nz] = normal.to_array().map(f32::to_bits);
        let [u, v] = uv.to_array().map(f32::to_bits);
        let rgba = u32::from_le_bytes(color.map(|c| (c.clamp(0., 1.) * 255.).round() as u8));
        Ok(Self {
            words: [x, y, z, nx, ny, nz, u, v, rgba],
            light_uv: light.map(|v| v.to_array().map(f32::to_bits)),
        })
    }

    fn position(self) -> Vec3 {
        Vec3::new(
            f32::from_bits(self.words[0]),
            f32::from_bits(self.words[1]),
            f32::from_bits(self.words[2]),
        )
    }
}

impl MeshAtlas {
    /// xyz, normal xyz, uv (f32 bits), then vertex RGBA8 in little-endian order.
    pub fn vertex_words(&self) -> &[u32] {
        &self.vertices
    }
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub fn upload<D: Device>(&self, device: &D) -> Result<GpuAtlas<D>, GeometryError> {
        if self.indices.is_empty() {
            return Err(GeometryError::InvalidMesh);
        }
        Ok(GpuAtlas {
            vertices: device.create_buffer(BufferKind::Storage, &self.vertices)?,
            indices: device.create_buffer(BufferKind::Index, &self.indices)?,
            light_uv: self
                .light_uv
                .as_ref()
                .map(|uv| device.create_buffer(BufferKind::Storage, uv))
                .transpose()?,
        })
    }

    pub fn insert(&mut self, mesh: &StaticMesh32) -> Result<Vec<Batch>, GeometryError> {
        self.insert_levels(mesh, false)
    }

    /// Streaming always uses the original triangles. Avoid generating two
    /// unused simplifications per object, and consolidate adjacent equal
    /// materials like StaticObject.Optimize. Keep controller boundaries intact.
    pub fn insert_full_detail(&mut self, mesh: &StaticMesh32) -> Result<Vec<Batch>, GeometryError> {
        self.insert_levels(mesh, true)
    }

    fn insert_levels(
        &mut self,
        mesh: &StaticMesh32,
        full_only: bool,
    ) -> Result<Vec<Batch>, GeometryError> {
        let limit = u32::MAX as usize / 4;
        if mesh.indices.is_empty()
            || !mesh.indices.len().is_multiple_of(3)
            || mesh
                .indices
                .iter()
                .any(|&v| v as usize >= mesh.vertices.len())
        {
            return Err(GeometryError::InvalidMesh);
        }
        // Reserve address space for all three levels before mutating the atlas.
        if mesh.indices.len() > (limit - self.indices.len()) / 3
            || mesh.vertices.len() > (limit - self.vertices.len()) / VERTEX_WORDS
        {
            return Err(GeometryError::Capacity);
        }
        let mut ranges: Vec<(usize, std::ops::Range<usize>, bool)> = vec![];
        let mut cursor = 0;
        for (index, b) in mesh.batches.iter().enumerate() {
            let end = b
                .first_index
                .checked_add(b.index_count)
                .ok_or(GeometryError::InvalidMesh)?;
            if b.first_index != cursor
                || end as usize > mesh.indices.len()
                || b.index_count == 0
                || !b.index_count.is_multiple_of(3)
            {
                return Err(GeometryError::InvalidMesh);
            }
            if full_only
                && mesh.controllers.is_empty()
                && let Some((source, indices, double)) = ranges.last_mut()
                && *double == b.double_sided
                && mesh.batches[*source].material == b.material
            {
                indices.end = end as usize;
            } else {
                ranges.push((index, cursor as usize..end as usize, b.double_sided));
            }
            cursor = end;
        }
        if ranges.is_empty() {
            ranges.push((0, 0..mesh.indices.len(), false));
        } else if cursor as usize != mesh.indices.len() {
            return Err(GeometryError::InvalidMesh);
        }

        // Weld only equal packed attributes. Distinct UVs and face-corner
        // normals can share positions but must never share a vertex fetch.
        let packed = mesh
            .vertices
            .iter()
            .map(Packed::new)
            .collect::<Result<Vec<_>, _>>()?;
        let mut welded = HashMap::new();
        let mut ids = vec![None; packed.len()];
        let mut result = Vec::with_capacity(ranges.len());
        for (source_batch, range, double_sided) in ranges {
            let mut faces: Vec<[u32; 3]> = mesh.indices[range]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|a| a.map(|v| *welded.entry(packed[v as usize]).or_insert(v)))
                .collect();
            let mut lods = Vec::with_capacity(3);
            loop {
                optimize::reorder(&mut faces);
                lods.push(self.append_level(&faces, &packed, &mut ids));
                if full_only || lods.len() == 3 {
                    break;
                }
                let coarse = optimize::simplify(&faces, &packed);
                if coarse.len() >= faces.len() || coarse.is_empty() {
                    break;
                }
                faces = coarse;
            }
            result.push(Batch {
                source_batch,
                double_sided,
                lods,
            });
        }
        Ok(result)
    }

    fn append_level(
        &mut self,
        faces: &[[u32; 3]],
        packed: &[Packed],
        ids: &mut [Option<u32>],
    ) -> Lod {
        let first_index = self.indices.len() as u32;
        let mut meshlets = vec![];
        let mut rest = faces;
        while !rest.is_empty() {
            let mut set = Vec::with_capacity(MAX_MESHLET_VERTICES);
            let start = self.indices.len() as u32;
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = -min;
            for tri in rest.iter().take(MAX_MESHLET_TRIANGLES) {
                let new = tri.iter().filter(|&v| !set.contains(v)).count();
                if set.len() + new > MAX_MESHLET_VERTICES {
                    break;
                }
                for &v in tri {
                    let vertex = packed[v as usize];
                    if !set.contains(&v) {
                        set.push(v);
                        min = min.min(vertex.position());
                        max = max.max(vertex.position());
                    }
                    // First-use order keeps the vertex fetch stream contiguous.
                    let id = ids[v as usize].get_or_insert_with(|| {
                        let index = self.vertices.len() / VERTEX_WORDS;
                        self.vertices.extend(vertex.words);
                        if vertex.light_uv.is_some() || self.light_uv.is_some() {
                            self.light_uv
                                .get_or_insert_with(|| vec![0; index * 2])
                                .extend(vertex.light_uv.unwrap_or_default());
                        }
                        index as u32
                    });
                    self.indices.push(*id);
                }
            }
            let index_count = self.indices.len() as u32 - start;
            meshlets.push(Meshlet {
                first_index: start,
                index_count,
                vertex_count: set.len() as u32,
                min,
                max,
            });
            rest = &rest[index_count as usize / 3..];
        }
        Lod {
            first_index,
            index_count: self.indices.len() as u32 - first_index,
            meshlets,
        }
    }
}
