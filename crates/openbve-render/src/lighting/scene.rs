//! BLAS lifetime follows a streamed atlas page for fixed objects. Rigid
//! animation only changes TLAS transforms. Deformation reuses the pool
//! while topology matches (cf. Studio bve-editor/src/bvh.rs:121-145).
use super::*;
use crate::geometry::{GpuAtlas, MAX_MESHLET_TRIANGLES, MeshAtlas, Meshlet, VERTEX_WORDS};
use crate::{Placement, Surface};
use openbve_rhi::{BufferKind, BufferUpload, Instance};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
struct Range(u32, u32, bool);

#[derive(Clone, Copy)]
pub struct BlasKey {
    range: Range,
    material: Option<crate::MaterialState>,
}
impl BlasKey {
    pub fn new(mesh: &Meshlet, material: Option<crate::MaterialState>) -> Self {
        Self {
            range: Range::new(mesh),
            material,
        }
    }
}
impl<D: AccelerationDevice> crate::TextureUpload<D> {
    /// Prewarm an incoming page without changing the active renderer.
    pub fn prewarm(
        &self,
        device: &D,
        page: &mut RoutePage<'_, D>,
        keys: &mut Vec<BlasKey>,
        limit: usize,
    ) -> Result<bool> {
        let materials = self
            .ready
            .as_ref()
            .ok_or(Invalid("textures not uploaded"))?;
        let mut batch = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while batch.len() < limit
            && let Some(key) = keys.pop()
        {
            let Some(cutout) = materials.caster(key.material)? else {
                continue;
            };
            let mut range = key.range;
            range.2 = cutout;
            if !page.fixed.contains_key(&range) && seen.insert(range) {
                batch.push((range, range.extract(&page.source)?));
            }
        }
        let inputs: Vec<_> = batch
            .iter()
            .map(|(key, tri)| openbve_rhi::BlasInput {
                vertices: &tri.vertices,
                indices: &tri.indices,
                opaque: !key.2,
            })
            .collect();
        let handles = device.enqueue_batch(&inputs)?;
        if handles.len() != batch.len() {
            return Err(Invalid("BLAS batch length"));
        }
        for ((key, _), handle) in batch.into_iter().zip(handles) {
            page.fixed.insert(key, handle);
            page.pending.push(key);
        }
        Ok(keys.is_empty())
    }
}

struct Triangles {
    vertices: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

impl Range {
    fn new(m: &Meshlet) -> Self {
        Self(m.first_index, m.index_count, false)
    }
    fn extract(self, atlas: &MeshAtlas) -> Result<Triangles> {
        let Self(first, count, _) = self;
        if count == 0 || !count.is_multiple_of(3) || count > 3 * MAX_MESHLET_TRIANGLES as u32 {
            return Err(Invalid("BLAS triangle count"));
        }
        let source = atlas
            .indices()
            .get(first as usize..first as usize + count as usize)
            .ok_or(Invalid("BLAS index range"))?;
        let mut remap = HashMap::new();
        let mut vertices = Vec::new();
        let mut indices = Vec::with_capacity(source.len());
        for &index in source {
            let local = remap.entry(index).or_insert_with(|| {
                // MeshAtlas validated these global vertex indices on insertion.
                let i = index as usize * VERTEX_WORDS;
                let words = atlas.vertex_words();
                let id = vertices.len() as u32;
                vertices.push([words[i], words[i + 1], words[i + 2]].map(f32::from_bits));
                id
            });
            indices.push(*local);
        }
        Ok(Triangles { vertices, indices })
    }
}

/// Immutable atlas and its compacted, instance-shared BLAS. Upload and
/// prewarm ahead of visibility to overlap native compaction with streaming.
pub struct RoutePage<'a, D: AccelerationDevice> {
    pub(super) gpu: GpuAtlas<D>,
    source: std::borrow::Cow<'a, MeshAtlas>,
    fixed: HashMap<Range, D::Blas>,
    pending: Vec<Range>,
}

/// Packed page vertices, indices and optional light UVs share a per-turn
/// transfer quota. The source atlas stays available for BLAS extraction.
pub struct PageUpload<D: AccelerationDevice> {
    source: Option<MeshAtlas>,
    vertices: Option<D::Buffer>,
    indices: Option<D::Buffer>,
    transfer: BufferUpload<D::Buffer>,
}
impl<D: AccelerationDevice> PageUpload<D> {
    pub fn new(source: MeshAtlas) -> Self {
        Self {
            source: Some(source),
            vertices: None,
            indices: None,
            transfer: Default::default(),
        }
    }
    pub fn advance(
        &mut self,
        device: &D,
        mut budget: u64,
    ) -> Result<Option<RoutePage<'static, D>>> {
        let source = self
            .source
            .as_ref()
            .ok_or(Invalid("finished mesh upload"))?;
        for (slot, kind, data) in [
            (
                &mut self.vertices,
                BufferKind::Storage,
                source.vertex_words(),
            ),
            (&mut self.indices, BufferKind::Index, source.indices()),
        ] {
            if slot.is_none() {
                *slot = self.transfer.advance(device, kind, data, &mut budget)?;
                if slot.is_none() {
                    return Ok(None);
                }
                self.transfer = BufferUpload::default();
            }
        }
        let light_uv = if let Some(uv) = &source.light_uv {
            let Some(buffer) =
                self.transfer
                    .advance(device, BufferKind::Storage, uv, &mut budget)?
            else {
                return Ok(None);
            };
            Some(buffer)
        } else {
            None
        };
        Ok(Some(RoutePage {
            gpu: GpuAtlas {
                vertices: self.vertices.take().ok_or(Invalid("missing vertices"))?,
                indices: self.indices.take().ok_or(Invalid("missing indices"))?,
                light_uv,
            },
            source: std::borrow::Cow::Owned(
                self.source.take().ok_or(Invalid("missing mesh source"))?,
            ),
            fixed: HashMap::new(),
            pending: Vec::new(),
        }))
    }
}

impl<'a, D: AccelerationDevice> RoutePage<'a, D> {
    pub fn upload(device: &D, source: &'a MeshAtlas) -> Result<Self> {
        Ok(Self {
            gpu: source.upload(device)?,
            source: std::borrow::Cow::Borrowed(source),
            fixed: HashMap::new(),
            pending: Vec::new(),
        })
    }
    /// Transfer the CPU triangle source along with a replaceable route page.
    pub fn upload_owned(device: &D, source: MeshAtlas) -> Result<Self> {
        Ok(Self {
            gpu: source.upload(device)?,
            source: std::borrow::Cow::Owned(source),
            fixed: HashMap::new(),
            pending: Vec::new(),
        })
    }
    fn stream(&mut self, device: &D, key: Range) -> Result<()> {
        if let std::collections::hash_map::Entry::Vacant(slot) = self.fixed.entry(key) {
            let tri = key.extract(&self.source)?;
            slot.insert(device.enqueue_blas(&tri.vertices, &tri.indices, !key.2)?);
            self.pending.push(key);
        }
        Ok(())
    }
    pub fn builds_ready(&mut self, device: &D) -> Result<bool> {
        // Last-in-first-out avoids polling the entire backlog on each frame.
        while let Some(&key) = self.pending.last() {
            let blas = self.fixed.get(&key).ok_or(Invalid("missing BLAS"))?;
            if !device.poll_blas(blas)? {
                return Ok(false);
            }
            self.pending.pop();
        }
        Ok(true)
    }
    pub fn resident_blas(&self) -> usize {
        self.fixed.len()
    }
    /// Retire only calls on an inactive page, after its last submission.
    pub fn retire(&mut self, limit: usize) -> bool {
        let _ = self.fixed.extract_if(|_, _| true).take(limit).count();
        self.fixed.is_empty()
    }
}

struct Slot<B> {
    geometry: Triangles,
    blas: B,
}
#[derive(Clone, Copy)]
enum Handle {
    Static(Range),
    Animated(usize),
}

pub(super) struct Pool<B>(Vec<Slot<B>>);

impl<B> Pool<B> {
    pub(super) fn new() -> Self {
        Self(Vec::new())
    }

    fn acquire<D: AccelerationDevice<Blas = B>>(
        &mut self,
        device: &D,
        active: usize,
        tri: Triangles,
    ) -> Result<()> {
        // Reuse the best matching free slot even after cars are reordered.
        let compatible = |s: &Slot<B>| {
            s.geometry.vertices.len() == tri.vertices.len() && s.geometry.indices == tri.indices
        };
        let free = &self.0[active..];
        if let Some(i) = free
            .iter()
            .position(|s| compatible(s) && s.geometry.vertices == tri.vertices)
            .or_else(|| free.iter().position(compatible))
        {
            self.0.swap(active, active + i);
            let slot = &mut self.0[active];
            if slot.geometry.vertices != tri.vertices {
                device.update_blas(&mut slot.blas, &tri.vertices, &tri.indices)?;
                slot.geometry = tri;
            }
        } else {
            let slot = Slot {
                blas: device.build_dynamic_blas(&tri.vertices, &tri.indices)?,
                geometry: tri,
            };
            if active == self.0.len() {
                self.0.push(slot);
            } else {
                self.0[active] = slot;
            }
        }
        Ok(())
    }
}

impl<D: AccelerationDevice> LitRenderer<D> {
    /// Schedule immutable route BLAS copies on the owning device queue.
    /// Raster-only views can share the streaming caller without any RT calls.
    pub fn prewarm(
        &self,
        device: &D,
        page: &mut RoutePage<'_, D>,
        meshes: &[&Meshlet],
    ) -> Result<()> {
        if self.path() == LightingPath::Inline {
            for mesh in meshes {
                page.stream(device, Range::new(mesh))?;
            }
        }
        Ok(())
    }

    pub(super) fn tlas(
        &mut self,
        device: &D,
        page: &mut RoutePage<'_, D>,
        camera: Camera,
        scene: &Scene<'_, D>,
    ) -> Result<Option<D::Tlas>> {
        let origin = FloatingOrigin::new(camera.eye.position);
        page.builds_ready(device)?;
        let mut transforms = Vec::new();
        for run in scene.runs {
            transforms.extend(run.transforms(origin)?);
        }
        let mut models = Vec::new();
        let mut active = 0;
        for (id, draw) in scene.draws.iter().enumerate() {
            let (surface, state) = self.base.materials.pack(draw)?;
            if matches!(surface, Surface::Glass) || state[2] & 32 != 0 {
                continue;
            }
            let mut range = Range::new(draw.meshlet);
            range.2 = matches!(surface, Surface::Cutout);
            let (handle, model) = match draw.placement {
                Placement::Moving { current, .. } if !range.2 => {
                    self.pool
                        .acquire(device, active, range.extract(&page.source)?)?;
                    active += 1;
                    (
                        Handle::Animated(active - 1),
                        origin.model_matrix(current.position, current.orientation),
                    )
                }
                placement => {
                    page.stream(device, range)?;
                    let model = if let Placement::Fixed(p) | Placement::Moving { current: p, .. } =
                        placement
                    {
                        origin.model_matrix(p.position, p.orientation)
                    } else if let Placement::Spline(i) = placement {
                        *transforms
                            .get(i as usize)
                            .ok_or(Invalid("spline instance"))?
                    } else {
                        return Err(Invalid("placement"));
                    };
                    (Handle::Static(range), model)
                }
            };
            models.push((id, handle, model));
        }
        if models.is_empty() {
            return Ok(None);
        }
        let mut instances = Vec::with_capacity(models.len());
        for (id, handle, model) in models {
            let blas = match handle {
                Handle::Static(key) => page.fixed.get(&key),
                Handle::Animated(i) => self.pool.0.get(i).map(|slot| &slot.blas),
            }
            .ok_or(Invalid("missing BLAS"))?;
            instances.push(Instance {
                blas,
                id: id as u32,
                mask: 255,
                transform: std::array::from_fn(|i| model.row(i).to_array()),
            });
        }
        Ok(Some(device.build_tlas(&instances)?))
    }
}
