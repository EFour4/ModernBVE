//! A tiled compute rasterizer over the portable single-storage RHI layout.
//! Frame history stays on the GPU. Readback is optional and only for inspection.
//! World and camera positions are subtracted before narrowing, following
//! LibRender2/BaseRenderer.cs:2153-2155. The motion convention (unjittered,
//! pixel units) follows Studio bve-fidelity/src/upscaler.rs.
use crate::{
    geometry::{
        GeometryError, GpuAtlas, MAX_MESHLET_TRIANGLES, Meshlet, SplinePipeline, SplineRun,
    },
    lighting::{LightingHistory, LightingPlan},
    material::{MATERIAL_WORDS, Materials},
    visibility::{self, Candidate, Culler},
};
use glam::{Mat4, Vec2, Vec3};
use openbve_math::{Aabb32, FloatingOrigin, Orientation64, WorldPos64};
use openbve_rhi::{
    Buffer, BufferKind, CommandEncoder, Device, IndexedIndirect, Queue, RhiError, Shader,
};

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error(transparent)]
    Rhi(#[from] RhiError),
    #[error(transparent)]
    Geometry(#[from] GeometryError),
    #[error(transparent)]
    Texture(#[from] crate::texture::TextureError),
    #[error(
        "material upload exceeds budget: {native} bytes of native mips, {grouped} bytes after grouping"
    )]
    MaterialBudget { native: u64, grouped: u64 },
    #[error("invalid frame input: {0}")]
    Invalid(&'static str),
}
use RenderError::Invalid;
pub(crate) type Result<T> = std::result::Result<T, RenderError>;

#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub position: WorldPos64,
    pub orientation: Orientation64,
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Pose,
    /// Unjittered, reverse-Z, LH, zero-to-one clip depth.
    pub projection: Mat4,
    pub extent: [u32; 2],
}

#[derive(Clone, Copy, Debug)]
pub enum Placement {
    Fixed(Pose),
    Moving {
        current: Pose,
        previous: Pose,
    },
    /// Zero-based instance in the concatenated spline runs.
    Spline(u32),
}

#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum Surface {
    Opaque,
    Cutout,
    Glass,
}

#[derive(Clone, Copy, Debug)]
pub struct Draw<'a> {
    pub meshlet: &'a Meshlet,
    pub placement: Placement,
    pub surface: Surface,
    pub color: [u8; 4],
    /// Index in the supplied slice of resident mip buffers.
    pub mip: Option<usize>,
    /// Native material state. Mutually exclusive with a streamed BC mip.
    pub material: Option<crate::MaterialState>,
}

#[derive(Clone, Copy)]
struct View {
    origin: FloatingOrigin,
    vp: Mat4,
    jitter: Vec2,
    extent: [u32; 2],
}

fn halton(mut i: u32, base: u32) -> f32 {
    let mut result = 0.;
    let mut weight = 1.;
    while i > 0 {
        weight /= base as f32;
        result += weight * (i % base) as f32;
        i /= base;
    }
    result
}

impl Camera {
    fn view(self, phase: u32) -> Result<View> {
        let [w, h] = self.extent;
        if w == 0 || h == 0 || w > 16384 || h > 16384 || w * h > 16_777_216 {
            return Err(Invalid("viewport"));
        }
        let origin = FloatingOrigin::new(self.eye.position);
        let jitter = Vec2::new(halton(phase + 1, 2), halton(phase + 1, 3)) - 0.5;
        let shift = Mat4::from_translation(Vec3::new(
            2. * jitter.x / w as f32,
            -2. * jitter.y / h as f32,
            0.,
        ));
        let vp =
            shift * self.projection * origin.view_matrix(self.eye.position, self.eye.orientation);
        Ok(View {
            origin,
            vp,
            jitter,
            extent: self.extent,
        })
    }
}

fn bounds(mesh: &Meshlet, m: Mat4) -> Aabb32 {
    let half = (mesh.max - mesh.min) * 0.5;
    let radius = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z;
    let center = m.transform_point3((mesh.max + mesh.min) * 0.5);
    // Account for roundoff between the bounds and vertex transforms.
    let pad = (center.abs() + radius.truncate() + 1.) * 1e-5;
    Aabb32::from_center_half(center.into(), (radius.truncate() + pad).into())
}

pub struct Readback {
    pub rgba: Vec<[u8; 4]>,
    /// Four-sample resolve before temporal filtering.
    pub current: Vec<[u8; 4]>,
    /// Conservative reversed depth (minimum over four samples).
    pub depth: Vec<f32>,
    /// Pixel displacement to the previous frame, excluding jitter.
    pub motion: Vec<Vec2>,
}

pub struct Frame<D: Device> {
    pub buffer: D::Buffer,
    /// Packed RGBA8 word offset, top-left row first.
    pub color: u32,
    pub depth: u32,
    pub motion: u32,
    raw: u32,
    nearest: u32,
    pub(crate) lighting: Option<LightingHistory>,
    view: View,
}

impl<D: Device> Frame<D> {
    pub fn read(&self, device: &D) -> Result<Readback> {
        let data = device.queue().read_buffer(&self.buffer)?;
        let [w, h] = self.view.extent;
        let n = (w * h) as usize;
        let range = |offset: u32, count: usize| {
            data.get(offset as usize..offset as usize + count)
                .ok_or(Invalid("truncated readback"))
        };
        Ok(Readback {
            current: range(self.raw, n)?
                .iter()
                .map(|x| x.to_le_bytes())
                .collect(),
            rgba: range(self.color, n)?
                .iter()
                .map(|x| x.to_le_bytes())
                .collect(),
            depth: range(self.depth, n)?
                .iter()
                .copied()
                .map(f32::from_bits)
                .collect(),
            motion: range(self.motion, n * 2)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|xy| Vec2::new(f32::from_bits(xy[0]), f32::from_bits(xy[1])))
                .collect(),
        })
    }
}

/// One renderer per view. Call reset on camera cuts and route changes.
pub struct Renderer<D: Device> {
    culler: Culler<D>,
    spline: SplinePipeline<D>,
    init: D::Pipeline,
    bin_early: D::Pipeline,
    bin_late: D::Pipeline,
    pub(crate) materials: Materials<D>,
    taa: D::Pipeline,
    phase: u32,
    last: Option<Frame<D>>,
    spare: Option<D::Buffer>,
    pub(crate) atlas: crate::ui::GpuAtlas<D>,
    pub(crate) presentation: Vec<u32>,
}

pub(crate) fn allocate(words: &mut u32, count: u32) -> Result<u32> {
    let base = *words;
    *words = base
        .checked_add(count)
        .filter(|n| *n <= u32::MAX / 4)
        .ok_or(Invalid("storage size"))?;
    Ok(base)
}

impl<D: Device> Renderer<D> {
    pub fn new(device: &D) -> Result<Self> {
        let compile =
            |source: &str, entry: &str| device.create_compute_pipeline(Shader::new(source, entry));
        let bins = include_str!("bin.wgsl");
        Ok(Self {
            culler: Culler::new(device)?,
            spline: SplinePipeline::new(device)?,
            init: compile(include_str!("init.wgsl"), "initialize")?,
            bin_early: compile(bins, "early")?,
            bin_late: compile(bins, "late")?,
            materials: Materials::empty(),
            taa: compile(include_str!("taa.wgsl"), "resolve")?,
            last: None,
            spare: None,
            atlas: Default::default(),
            presentation: Vec::new(),
            phase: 0,
        })
    }
    pub fn reset(&mut self) {
        self.last = None;
        self.spare = None;
        self.phase = 0;
    }

    /// Replace the native image set, preserving the old set if upload fails.
    pub fn set_textures(
        &mut self,
        device: &D,
        images: Vec<openbve_formats::RawImageRgba8>,
    ) -> Result<()> {
        self.materials = Materials::upload(device, images)?;
        self.reset();
        Ok(())
    }

    /// Submit both visibility phases, four-sample coverage, weighted glass
    /// compositing and temporal resolve without CPU visibility queries.
    pub fn render(
        &mut self,
        device: &D,
        camera: Camera,
        atlas: &GpuAtlas<D>,
        draws: &[Draw<'_>],
        runs: &[SplineRun],
        mips: &[&D::Buffer],
    ) -> Result<&Frame<D>> {
        self.render_frame(
            device,
            camera,
            FrameScene {
                atlas,
                draws,
                runs,
                mips,
            },
            None,
        )
    }

    pub(crate) fn render_frame(
        &mut self,
        device: &D,
        camera: Camera,
        scene: FrameScene<'_, D>,
        lighting: Option<LightingPlan<'_, D>>,
    ) -> Result<&Frame<D>> {
        let FrameScene {
            atlas,
            draws,
            runs,
            mips,
        } = scene;
        let history = self
            .last
            .as_ref()
            .filter(|h| h.view.extent == camera.extent);
        let phase = if history.is_some() { self.phase } else { 0 };
        let view = camera.view(phase)?;
        let previous = history.map_or(view, |h| h.view);
        let [w, h] = camera.extent;
        let n = w * h;
        let mut encoder = device.create_encoder();
        if draws.len() > 65535 * 64 {
            return Err(Invalid("meshlet count"));
        }
        let spline = if runs.is_empty() {
            None
        } else {
            Some(
                self.spline
                    .dispatch(device, &mut encoder, view.origin, runs)?,
            )
        };
        // Dispatch validates the aggregate instance count before summing.
        let instances: u32 = runs.iter().map(|run| run.count).sum();
        let mut candidates = Vec::with_capacity(draws.len());
        let mut transforms = Vec::new();
        for (i, draw) in draws.iter().enumerate() {
            let mesh = draw.meshlet;
            if mesh.index_count == 0
                || !mesh.index_count.is_multiple_of(3)
                || mesh.index_count / 3 > MAX_MESHLET_TRIANGLES as u32
                || mesh
                    .first_index
                    .checked_add(mesh.index_count)
                    .is_none_or(|end| end > atlas.indices.size_bytes() / 4)
            {
                return Err(Invalid("meshlet index range"));
            }
            let model = |v: View, p: Pose| v.origin.model_matrix(p.position, p.orientation);
            let (now, old) = match draw.placement {
                Placement::Fixed(p) => (model(view, p), model(previous, p)),
                Placement::Moving {
                    current,
                    previous: p,
                } => (model(view, current), model(previous, p)),
                Placement::Spline(id) => {
                    if id >= instances {
                        return Err(Invalid("spline instance"));
                    }
                    // initialize transforms local bounds on the GPU. The old
                    // model only needs the change in floating origin.
                    (
                        Mat4::IDENTITY,
                        Mat4::from_translation(previous.origin.relative(view.origin.anchor).0),
                    )
                }
            };
            transforms.push((now, old));
            candidates.push(Candidate {
                current: bounds(mesh, now),
                previous: if matches!(draw.placement, Placement::Spline(_)) {
                    bounds(mesh, now)
                } else {
                    bounds(mesh, old)
                },
                draw: IndexedIndirect {
                    first_index: mesh.first_index,
                    index_count: mesh.index_count,
                    base_vertex: 0,
                    first_instance: i as u32,
                    instance_count: 1,
                },
            });
        }
        let (mut data, layout) =
            visibility::header(&candidates, view.vp, previous.vp, camera.extent)?;
        let mut words = layout.words;
        let base = data.len();
        const FRAME_WORDS: u32 = 22;
        data.resize(base + FRAME_WORDS as usize, 0);
        allocate(&mut words, FRAME_WORDS)?;
        let mut copies = Vec::new();
        let mut reserve = |buf, count: u32| {
            let dst = allocate(&mut words, count)?;
            copies.push((buf, dst, count));
            Ok::<_, RenderError>(dst)
        };
        let vertices = reserve(&atlas.vertices, atlas.vertices.size_bytes() / 4)?;
        let indices = reserve(&atlas.indices, atlas.indices.size_bytes() / 4)?;
        let spline_base = if let Some(buf) = &spline {
            reserve(buf, instances * 16)?
        } else {
            0
        };
        let mut offsets = Vec::new();
        for buf in mips {
            offsets.push(reserve(*buf, buf.size_bytes() / 4)?);
        }
        if lighting.is_some()
            && let Some(masks) = &self.materials.masks
        {
            data[base + 19] = reserve(masks, masks.size_bytes() / 4)?;
        }
        // Each draw references a current and previous model matrix. Spline
        // instances point directly at the GPU-generated table.
        let records = allocate(&mut words, draws.len() as u32 * 5)?;
        let table = data.len();
        data.resize(table + draws.len() * 5, 0);
        data[base + 17] = allocate(&mut words, (draws.len() * MATERIAL_WORDS) as u32)?;
        let materials = data.len();
        data.resize(materials + draws.len() * MATERIAL_WORDS, 0);
        for (i, (draw, (now, old))) in draws.iter().zip(transforms).enumerate() {
            let matrix = if let Placement::Spline(id) = draw.placement {
                spline_base + id * 16
            } else {
                let offset = allocate(&mut words, 16)?;
                data.extend(now.to_cols_array().map(f32::to_bits));
                offset
            };
            let old_offset = allocate(&mut words, 16)?;
            data.extend(old.to_cols_array().map(f32::to_bits));
            let mip = match draw.mip {
                Some(k) => *offsets.get(k).ok_or(Invalid("mip index"))?,
                None => 0,
            };
            let (surface, state) = self.materials.pack(draw)?;
            let state_offset = materials + MATERIAL_WORDS * i;
            data[state_offset..state_offset + MATERIAL_WORDS].copy_from_slice(&state);
            let start = table + 5 * i;
            data[start..start + 5].copy_from_slice(&[
                matrix,
                old_offset,
                surface as u32,
                u32::from_le_bytes(draw.color),
                mip,
            ]);
        }
        // Per 16x16 tile: count, overflow list head and 128 packed keys.
        // The shared spill pool lets a dense station or cab consume spare
        // capacity from sky tiles. Bound extra frame storage to 16 MiB.
        let tile_count = w.div_ceil(16) * h.div_ceil(16);
        let tiles = allocate(&mut words, tile_count * 130)?;
        let triangles: u32 = draws.iter().map(|d| d.meshlet.index_count / 3).sum();
        let spill_entries = (triangles.saturating_sub(128).min(1024) * tile_count).min(1 << 21);
        data[base + 20] = allocate(&mut words, spill_entries * 2)?;
        data[base + 21] = words;
        let raw = allocate(&mut words, n)?;
        let motion = allocate(&mut words, n * 2)?;
        let nearest = allocate(&mut words, n)?;
        let expected = allocate(&mut words, n)?;
        let old_color = allocate(&mut words, n)?;
        let old_depth = allocate(&mut words, n)?;
        let color = allocate(&mut words, n)?;
        let delta = previous.jitter - view.jitter;
        data[base..base + 16].copy_from_slice(&[
            vertices,
            indices,
            records,
            tiles,
            raw,
            motion,
            nearest,
            expected,
            old_color,
            old_depth,
            color,
            u32::from(history.is_some()),
            delta.x.to_bits(),
            delta.y.to_bits(),
            spline_base,
            tile_count,
        ]);
        let lit = lighting
            .as_ref()
            .map(|plan| {
                plan.pack(
                    &mut words,
                    &mut data,
                    base,
                    camera,
                    phase,
                    history.and_then(|f| f.lighting),
                )
            })
            .transpose()?;
        // Reserve the tail of the actual allocation, even when reusing
        // a larger spare. A fullscreen fragment shader can address this
        // metadata and the resolved image without copying the image.
        let tail = if self.presentation.is_empty() {
            0
        } else {
            let count = u32::try_from(self.presentation.len() + 1)
                .map_err(|_| Invalid("presentation metadata"))?;
            allocate(&mut words, count)?;
            allocate(&mut words, self.atlas.len_words())?;
            count
        };
        // Ping-pong storage retains the previous image until all three
        // history copies finish. Upload only transforms and draw metadata.
        let buffer = match self.spare.take() {
            Some(buf) if history.is_some() && buf.size_bytes() / 4 >= words => buf,
            _ => {
                let mut zeros = Vec::new();
                zeros
                    .try_reserve_exact(words as usize)
                    .map_err(|_| Invalid("frame allocation"))?;
                zeros.resize(words as usize, 0);
                device.create_buffer(BufferKind::Storage, &zeros)?
            }
        };
        let input = device.create_buffer(BufferKind::Storage, &data)?;
        if tail != 0 {
            self.presentation.push(color);
            let metadata = device.create_buffer(BufferKind::Storage, &self.presentation)?;
            self.presentation.clear();
            self.atlas.copy(
                &mut encoder,
                &buffer,
                buffer.size_bytes() / 4 - tail - self.atlas.len_words(),
            )?;
            encoder.copy_words(&metadata, 0, &buffer, buffer.size_bytes() / 4 - tail, tail)?;
        }
        encoder.copy_words(&input, 0, &buffer, 0, base as u32)?;
        encoder.copy_words(&input, base as u32, &buffer, layout.words, FRAME_WORDS)?;
        if !draws.is_empty() {
            encoder.copy_words(
                &input,
                table as u32,
                &buffer,
                records,
                lit.as_ref().map_or(data.len(), |l| l.input) as u32 - table as u32,
            )?;
        }
        if let Some(l) = &lit {
            encoder.copy_words(
                &input,
                l.input as u32,
                &buffer,
                data[base + 16],
                (data.len() - l.input) as u32,
            )?;
            if let Some(last) = history
                && let Some((src, dst, count)) = l.copy
            {
                encoder.copy_words(&last.buffer, src, &buffer, dst, count)?;
            }
        }
        for (src, dst, count) in copies {
            encoder.copy_words(src, 0, &buffer, dst, count)?;
        }
        if let Some(last) = history {
            for (src, dst) in [
                (last.depth, layout.previous_depth),
                (last.color, old_color),
                (last.nearest, old_depth),
            ] {
                encoder.copy_words(&last.buffer, src, &buffer, dst, n)?;
            }
        }
        let groups = [w.div_ceil(8), h.div_ceil(8), 1];
        let bins = [(draws.len() as u32).div_ceil(64).max(1), 1, 1];
        encoder.dispatch(
            &self.init,
            &buffer,
            [bins[0].max(tile_count.div_ceil(64)), 1, 1],
        )?;
        self.culler.early(&mut encoder, &buffer, &layout)?;
        encoder.dispatch(&self.bin_early, &buffer, bins)?;
        let raster = self.materials.pipeline(device)?;
        encoder.dispatch(raster, &buffer, groups)?;
        self.culler.late(&mut encoder, &buffer, &layout)?;
        encoder.dispatch(&self.bin_late, &buffer, bins)?;
        encoder.dispatch(raster, &buffer, groups)?;
        if let Some(plan) = lighting {
            encoder = plan.execute(device, encoder, &buffer, groups, bins[0])?;
        }
        encoder.dispatch(&self.taa, &buffer, groups)?;
        device.queue().submit(encoder)?;
        self.phase = (phase + 1) % 16;
        self.spare = self.last.take().map(|frame| frame.buffer);
        Ok(self.last.insert(Frame {
            buffer,
            raw,
            color,
            view,
            depth: layout.current_depth,
            motion,
            nearest,
            lighting: lit.and_then(|l| l.history),
        }))
    }
}

pub(crate) struct FrameScene<'a, D: Device> {
    pub atlas: &'a GpuAtlas<D>,
    pub draws: &'a [Draw<'a>],
    pub runs: &'a [SplineRun],
    pub mips: &'a [&'a D::Buffer],
}

#[cfg(all(test, windows))]
#[test]
fn dense_tiles_share_spill_space_and_mark_only_exhausted_bins() -> Result<()> {
    use openbve_rhi::{AdapterPreference, dx11::Dx11Device};

    // 32 groups compete for one tile's inline slots and the shared pool.
    // The second tile remains sparse even when the pool is exhausted.
    let source = [
        include_str!("bin.wgsl"),
        "
        @compute @workgroup_size(64)
        fn fill(@builtin(global_invocation_id) id:vec3u) {
            insert_key(0u,22u,id.x);
            if id.x<10 {insert_key(0u,152u,id.x);}
        }",
    ]
    .join("\n");
    let device = Dx11Device::new(AdapterPreference::Warp)?;
    let pipeline = device.create_compute_pipeline(Shader::new(&source, "fill"))?;
    for capacity in [1920, 1919] {
        let mut words = vec![0; 282 + 2 * capacity];
        words[20] = 282;
        words[21] = words.len() as u32;
        let buffer = device.create_buffer(BufferKind::Storage, &words)?;
        let mut encoder = device.create_encoder();
        encoder.dispatch(&pipeline, &buffer, [32, 1, 1])?;
        device.queue().submit(encoder)?;
        let data = device.queue().read_buffer(&buffer)?;
        assert_eq!(&data[152..154], &[10, 0]);
        assert_eq!(data[22] & 0x7fff_ffff, 2048);
        assert_eq!(data[22] >> 31, u32::from(capacity < 1920));
        let mut keys = data[24..152].to_vec();
        let mut node = data[23] as usize;
        for _ in 0..capacity {
            assert!(node >= 282);
            keys.push(data[node]);
            node = data[node + 1] as usize;
        }
        assert_eq!(node, 0);
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), 128 + capacity);
        assert!(keys.iter().all(|&v| v < 2048));
    }
    Ok(())
}
