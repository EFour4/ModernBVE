//! Immutable GPU geometry pages and spline instancing.
//!
//! Vertex fields and per-face draw keys adapt Studio's bve-editor/src/meshdata.rs
//! (LICENSE-Studio-MIT). Keep the simulator's +Z and original winding since our
//! projection is left-handed. Material and controller identity stay with the
//! source batches, including Face2 culling overrides (BaseRenderer.cs 1602).
mod derived;
mod optimize;
mod spline;
#[cfg(test)]
mod tests;

pub use derived::*;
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

#[derive(Debug, Clone, PartialEq)]
pub struct Meshlet {
    pub first_index: u32,
    pub index_count: u32,
    pub vertex_count: u32,
    pub min: Vec3,
    pub max: Vec3,
    pub center: Vec3,
    pub radius: f32,
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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
        self.insert_protected(mesh, MeshRole::General, None)
    }

    /// Insert a mesh with up to 3 safe edge-collapse LOD tiers while obeying the
    /// Railway Geometry Protection Whitelist (cab interiors, rails, signals,
    /// thin <= 3 cm catenary wires/droppers/poles, and coplanar < 15 mm decals).
    pub fn insert_protected(
        &mut self,
        mesh: &StaticMesh32,
        role: MeshRole,
        source_hint: Option<&str>,
    ) -> Result<Vec<Batch>, GeometryError> {
        let derived = DerivedGeometry::build(mesh, role, source_hint, true, false)?;
        self.append_derived(&derived)
    }

    /// Streaming always uses the original triangles. Avoid generating two
    /// unused simplifications per object, and consolidate adjacent equal
    /// materials like StaticObject.Optimize. Keep controller boundaries intact.
    pub fn insert_full_detail(&mut self, mesh: &StaticMesh32) -> Result<Vec<Batch>, GeometryError> {
        let derived = DerivedGeometry::build(mesh, MeshRole::General, None, false, true)?;
        self.append_derived(&derived)
    }

    /// Append a pre-built or disk-cached `DerivedGeometry` directly into this atlas
    /// by rebasing vertex and index offsets without re-welding or re-simplifying.
    pub fn append_derived(
        &mut self,
        derived: &DerivedGeometry,
    ) -> Result<Vec<Batch>, GeometryError> {
        let limit = u32::MAX as usize / 4;
        if derived.indices.is_empty()
            || !derived.indices.len().is_multiple_of(3)
            || !derived.vertices.len().is_multiple_of(VERTEX_WORDS)
        {
            return Err(GeometryError::InvalidMesh);
        }
        if derived.indices.len() > limit.saturating_sub(self.indices.len())
            || derived.vertices.len() > limit.saturating_sub(self.vertices.len())
        {
            return Err(GeometryError::Capacity);
        }
        let vertex_base = (self.vertices.len() / VERTEX_WORDS) as u32;
        let index_base = self.indices.len() as u32;
        let added_verts = derived.vertices.len() / VERTEX_WORDS;

        self.vertices.extend_from_slice(&derived.vertices);
        match (&mut self.light_uv, &derived.light_uv) {
            (Some(dst), Some(src)) => dst.extend_from_slice(src),
            (Some(dst), None) => dst.resize(dst.len() + added_verts * 2, 0),
            (None, Some(src)) => {
                let mut uv = vec![0u32; vertex_base as usize * 2 + src.len()];
                uv[vertex_base as usize * 2..].copy_from_slice(src);
                self.light_uv = Some(uv);
            }
            (None, None) => {}
        }
        self.indices
            .extend(derived.indices.iter().map(|&idx| idx + vertex_base));

        let mut result = Vec::with_capacity(derived.batches.len());
        for batch in &derived.batches {
            let lods = batch
                .lods
                .iter()
                .map(|lod| Lod {
                    first_index: lod.first_index + index_base,
                    index_count: lod.index_count,
                    meshlets: lod
                        .meshlets
                        .iter()
                        .map(|m| Meshlet {
                            first_index: m.first_index + index_base,
                            ..m.clone()
                        })
                        .collect(),
                })
                .collect();
            result.push(Batch {
                source_batch: batch.source_batch,
                double_sided: batch.double_sided,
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
            let mut positions = Vec::with_capacity(MAX_MESHLET_VERTICES);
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
                        let p = vertex.position();
                        set.push(v);
                        positions.push(p);
                        min = min.min(p);
                        max = max.max(p);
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
            let center = (min + max) * 0.5;
            let radius = positions
                .iter()
                .map(|p| p.distance_squared(center))
                .fold(0.0f32, f32::max)
                .sqrt();
            let index_count = self.indices.len() as u32 - start;
            meshlets.push(Meshlet {
                first_index: start,
                index_count,
                vertex_count: set.len() as u32,
                min,
                max,
                center,
                radius,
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

fn compute_inferred_wrap(mesh: &StaticMesh32) -> [bool; 2] {
    let mut inferred = [false; 2];
    for v in mesh
        .indices
        .iter()
        .filter_map(|&i| mesh.vertices.get(i as usize))
    {
        inferred[0] |= !(0.0..=1.0).contains(&v.uv.x);
        inferred[1] |= !(0.0..=1.0).contains(&v.uv.y);
    }
    inferred
}
