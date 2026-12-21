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
    /// Resident overlap geometry. Visible to CSM and rays only.
    Caster(Pose),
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
        let jitter = if phase == u32::MAX {
            Vec2::ZERO
        } else {
            Vec2::new(halton(phase + 1, 2), halton(phase + 1, 3)) - 0.5
        };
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
    /// Coverage resolve before temporal filtering.
    pub current: Vec<[u8; 4]>,
    /// Conservative reversed depth (minimum over all samples).
    pub depth: Vec<f32>,
    /// Pixel displacement to the previous frame, excluding jitter.
    pub motion: Vec<Vec2>,
}

/// Debug settings are per renderer. Zero selects the native static sampler.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Diagnostics {
    pub aov: Aov,
    pub capture: Option<Aov>,
    pub pick: Option<[u32; 2]>,
    pub anisotropy: u8,
    pub native_anisotropy: u8,
    pub mip_bias: f32,
    pub motion_blur: f32,
    pub force_mip0: bool,
    pub disable_taa: bool,
    pub capsule_fit: bool,
    pub legacy_glow_fix: bool,
    pub suppress_glow: bool,
    pub rays: Option<RaySettings>,
    pub shadows: Option<Shadows>,
    pub cab_near: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadows {
    pub count: u8,
    pub reach: f32,
    pub strength: f32,
    pub bias: f32,
    pub normal: f32,
    pub filter: f32,
    pub cull: bool,
}
impl Default for Shadows {
    fn default() -> Self {
        Self {
            count: 4,
            reach: 400.,
            strength: 1.,
            bias: 0.,
            normal: 0.8,
            filter: 1.5,
            cull: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RaySettings {
    pub sun: bool,
    pub layers: u8,
    pub ao: u8,
    pub gi: u8,
    pub bounces: u8,
    pub samples: u8,
    pub reach: f32,
    pub reflection: f32,
    pub raw: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Aov {
    #[default]
    Final,
    Albedo,
    Normal,
    Roughness,
    Mip,
    Clusters,
    Gi,
}

pub struct PixelHit {
    pub draw: usize,
    pub surface: Surface,
    pub flags: u32,
    pub overlay: Option<usize>,
    pub position: glam::DVec3,
    pub lod: f32,
    pub roughness: f32,
}

pub struct Frame<D: Device> {
    pub lights: Vec<crate::lighting::LocalLight>,
    pick: Option<u32>,
    diagnostic_color: Option<u32>,
    pub buffer: D::Buffer,
    resident: Option<(std::sync::Arc<()>, u32)>,
    /// Packed RGBA8 word offset, top-left row first.
    pub color: u32,
    /// Presentation source after optional native-resolution reconstruction.
    pub output: u32,
    pub depth: u32,
    pub motion: u32,
    raw: u32,
    nearest: u32,
    reset_history: bool,
    cab_plane: Option<u32>,
    upscale_extent: Option<[u32; 2]>,
    pub(crate) lighting: Option<LightingHistory>,
    /// Word offset of the 4-word GPU auto-exposure state `[adapted_ev, target_ev, avg_log2, valid]`.
    pub exposure_state: Option<u32>,
    view: View,
}

#[derive(Debug, Default)]
pub struct TileStats {
    pub tiles: usize,
    pub spilled: usize,
    pub exhausted: usize,
    pub peak: u32,
}

impl<D: Device> Frame<D> {
    /// Pre-TAA color and nearest depth (word offsets), and pixel jitter.
    pub fn temporal_input(&self) -> (u32, u32, [f32; 2]) {
        (self.raw, self.nearest, self.view.jitter.to_array())
    }

    /// The previous frame is unavailable or invalid for this projection.
    pub fn temporal_reset(&self) -> bool {
        self.reset_history
    }

    /// Synchronous inspection for a diagnostic capture only. Distinguish
    /// ordinary spill-list use from a tile forced to scan the full scene.
    pub fn tile_stats(&self, device: &D) -> Result<TileStats> {
        let data = device.queue().read_buffer(&self.buffer)?;
        let base = *data.first().ok_or(Invalid("empty frame"))? as usize;
        let header = data
            .get(base..base + 48)
            .ok_or(Invalid("truncated frame header"))?;
        let start = header[3] as usize;
        let count = header[15] as usize;
        let bins = data
            .get(start..start + 130 * count)
            .ok_or(Invalid("truncated tile bins"))?;
        let mut stats = TileStats {
            tiles: count,
            ..Default::default()
        };
        for bin in bins.as_chunks::<130>().0 {
            let entries = bin[0] & 0x7fff_ffff;
            stats.spilled += usize::from(entries > 128);
            stats.exhausted += usize::from(bin[0] >> 31 != 0);
            stats.peak = stats.peak.max(entries);
        }
        Ok(stats)
    }

    /// Synchronous on demand only. A draw index is valid only for this frame's draw slice.
    pub fn inspect(&self, device: &D) -> Result<Option<PixelHit>> {
        let idx = self.pick.ok_or(Invalid("no pixel requested"))? as usize;
        let data = device.queue().read_buffer(&self.buffer)?;
        let base = *data.first().ok_or(Invalid("empty frame"))? as usize;
        let word = |i: usize| {
            data.get(i)
                .copied()
                .ok_or(Invalid("truncated pixel readback"))
        };
        let hit = word(base + 53)?;
        if hit == 0 {
            return Ok(None);
        }
        let g = word(word(base + 16)? as usize + 1)? as usize + idx * 8;
        let component = |n| word(g + n).map(f32::from_bits);
        let draw = hit as usize - 1;
        let surface = match word(word(base + 2)? as usize + draw * 5 + 2)? {
            0 => Surface::Opaque,
            1 => Surface::Cutout,
            2 => Surface::Glass,
            _ => return Err(Invalid("surface")),
        };
        let flags = word(word(base + 17)? as usize + draw * MATERIAL_WORDS + 2)? & 255;
        Ok(Some(PixelHit {
            draw,
            surface,
            flags,
            overlay: word(base + 54)?.checked_sub(1).map(|x| x as usize),
            position: self.view.origin.anchor.0
                + glam::Vec3::new(component(0usize)?, component(1)?, component(2)?).as_dvec3(),
            lod: f32::from_bits(word(base + 55)?),
            roughness: component(7)?,
        }))
    }
    /// Read only the requested color plane from the diagnostic, resolved or
    /// post-reconstruction output. Vendor output is available after present.
    pub fn capture_color(&self, device: &D, display: Option<[u32; 2]>) -> Result<Vec<u8>> {
        let data = device.queue().read_buffer(&self.buffer)?;
        let offset = self.diagnostic_color.unwrap_or(if display.is_some() {
            self.output
        } else {
            self.color
        }) as usize;
        let [w, h] = display.unwrap_or(self.view.extent);
        let n = (w as usize)
            .checked_mul(h as usize)
            .ok_or(Invalid("capture size"))?;
        let words = data
            .get(offset..offset.saturating_add(n))
            .ok_or(Invalid("capture buffer"))?;
        if let Some(plane) = self.cab_plane
            && offset == self.output as usize
        {
            let start = plane as usize;
            let overlay = data
                .get(start..start.saturating_add(n))
                .ok_or(Invalid("cab image size"))?;
            return Ok(words
                .iter()
                .zip(overlay)
                .flat_map(|(&base, &cab)| if cab == 0 { base } else { cab }.to_le_bytes())
                .collect());
        }
        Ok(words.iter().flat_map(|v| v.to_le_bytes()).collect())
    }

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
    pub(crate) diagnostics: Diagnostics,
    culler: Culler<D>,
    spline: SplinePipeline<D>,
    init: D::Pipeline,
    bin_early: D::Pipeline,
    bin_late: D::Pipeline,
    bin_wide: D::Pipeline,
    pub(crate) materials: Materials<D>,
    taa: D::Pipeline,
    upscale: Option<D::Pipeline>,
    pub(crate) upscale_target: Option<([u32; 2], u8)>,
    pub(crate) vehicle_start: u32,
    coverage_samples: u32,
    vendor_output: Option<[u32; 2]>,
    phase: u32,
    last: Option<Frame<D>>,
    history_valid: bool,
    spare: Option<Frame<D>>,
    candidates: Vec<Candidate>,
    transforms: Vec<(Mat4, Mat4)>,
    input_words: Vec<u32>,
    pub(crate) atlas: crate::ui::GpuAtlas<D>,
    pub(crate) presentation: Vec<u32>,
}

/// CPU-only staging can overlap TLAS recording without sharing a device,
/// command allocator, page handle or mutable animation state between threads.
pub(crate) struct VisibilityJob {
    view: View,
    previous: View,
    index_count: u32,
    candidates: Vec<Candidate>,
    transforms: Vec<(Mat4, Mat4)>,
    input_words: Vec<u32>,
}
pub(crate) struct PreparedVisibility {
    job: VisibilityJob,
    layout: visibility::Layout,
}
impl VisibilityJob {
    pub(crate) fn run(mut self, draws: &[Draw<'_>], instances: u32) -> Result<PreparedVisibility> {
        let (view, previous) = (self.view, self.previous);
        let candidates = &mut self.candidates;
        let transforms = &mut self.transforms;
        candidates.clear();
        transforms.clear();
        candidates.reserve(draws.len());
        transforms.reserve(draws.len());
        for (i, draw) in draws.iter().enumerate() {
            let mesh = draw.meshlet;
            if mesh.index_count == 0
                || !mesh.index_count.is_multiple_of(3)
                || mesh.index_count / 3 > MAX_MESHLET_TRIANGLES as u32
                || mesh
                    .first_index
                    .checked_add(mesh.index_count)
                    .is_none_or(|end| end > self.index_count)
            {
                return Err(Invalid("meshlet index range"));
            }
            let model = |v: View, p: Pose| v.origin.model_matrix(p.position, p.orientation);
            let (now, old) = match draw.placement {
                Placement::Fixed(p) | Placement::Caster(p) => (model(view, p), model(previous, p)),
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
            let current = bounds(mesh, now);
            candidates.push(Candidate {
                current,
                previous: if matches!(draw.placement, Placement::Spline(_)) {
                    current
                } else {
                    bounds(mesh, old)
                },
                draw: IndexedIndirect {
                    first_index: mesh.first_index,
                    index_count: mesh.index_count,
                    base_vertex: 0,
                    first_instance: i as u32,
                    instance_count: u32::from(!matches!(draw.placement, Placement::Caster(_))),
                },
            });
        }
        let (data, layout) = visibility::header(
            candidates,
            view.vp,
            previous.vp,
            view.extent,
            std::mem::take(&mut self.input_words),
        )?;
        self.input_words = data;
        Ok(PreparedVisibility { job: self, layout })
    }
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
            diagnostics: Default::default(),
            culler: Culler::new(device)?,
            spline: SplinePipeline::new(device)?,
            init: compile(include_str!("init.wgsl"), "initialize")?,
            bin_early: compile(bins, "early")?,
            bin_late: compile(bins, "late")?,
            bin_wide: compile(bins, "wide")?,
            materials: Materials::empty(),
            upscale: None,
            upscale_target: None,
            vehicle_start: u32::MAX,
            taa: compile(include_str!("taa.wgsl"), "resolve")?,
            coverage_samples: 4,
            vendor_output: None,
            last: None,
            history_valid: false,
            spare: None,
            candidates: Vec::new(),
            transforms: Vec::new(),
            input_words: Vec::new(),
            atlas: Default::default(),
            presentation: Vec::new(),
            phase: 0,
        })
    }
    /// Invalidate temporal history while keeping the ping-pong storage alive.
    /// Dropping multi-hundred-MiB buffers on camera cuts spikes VRAM while
    /// earlier frames are still in flight.
    pub fn reset(&mut self) {
        self.invalidate_history();
    }
    pub(crate) fn release_storage(&mut self) {
        self.last = None;
        self.spare = None;
        self.invalidate_history();
    }

    /// Reserve space for a native resolution temporal resolve immediately
    /// before the UI atlas in the presentation tail.
    pub fn set_vendor_output(&mut self, extent: Option<[u32; 2]>) {
        self.vendor_output = extent;
    }

    /// Page-local IDs and transforms changed, but the ping-pong storage
    /// can still be used once its depth history has been cleared.
    pub(crate) fn invalidate_history(&mut self) {
        self.history_valid = false;
        self.phase = 0;
        self.invalidate_residency();
    }
    pub(crate) fn invalidate_residency(&mut self) {
        for f in [&mut self.last, &mut self.spare].into_iter().flatten() {
            f.resident = None;
        }
    }

    /// Set the number of spatial samples per pixel in both visibility passes.
    pub fn set_coverage_samples(&mut self, count: u32) -> Result<()> {
        if !matches!(count, 1 | 2 | 4 | 8) {
            return Err(Invalid("coverage sample count"));
        }
        if count != self.coverage_samples {
            self.coverage_samples = count;
            self.reset();
        }
        Ok(())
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

    /// Submit both visibility phases, per-sample coverage, weighted glass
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
                prepared: None,
                identity: None,
                atlas,
                draws,
                runs,
                mips,
            },
            None,
        )
    }

    pub(crate) fn visibility_job(
        &mut self,
        camera: Camera,
        index_count: u32,
    ) -> Result<VisibilityJob> {
        let history = self
            .last
            .as_ref()
            .filter(|h| self.history_valid && h.view.extent == camera.extent);
        let view = camera.view(
            if self.diagnostics.disable_taa || self.diagnostics.aov != Aov::Final {
                u32::MAX
            } else if history.is_some() {
                self.phase
            } else {
                0
            },
        )?;
        Ok(VisibilityJob {
            view,
            previous: history.map_or(view, |h| h.view),
            index_count,
            candidates: std::mem::take(&mut self.candidates),
            transforms: std::mem::take(&mut self.transforms),
            input_words: std::mem::take(&mut self.input_words),
        })
    }

    pub(crate) fn render_frame(
        &mut self,
        device: &D,
        camera: Camera,
        scene: FrameScene<'_, D>,
        lighting: Option<LightingPlan<'_, D>>,
    ) -> Result<&Frame<D>> {
        let FrameScene {
            identity,
            prepared,
            atlas,
            draws,
            runs,
            mips,
        } = scene;
        let mut encoder = device.create_encoder();
        if draws.len() > 65535 * 64 {
            return Err(Invalid("meshlet count"));
        }
        let spline = if runs.is_empty() {
            None
        } else {
            Some(self.spline.dispatch(
                device,
                &mut encoder,
                FloatingOrigin::new(camera.eye.position),
                runs,
            )?)
        };
        // Dispatch validates the aggregate instance count before summing.
        let instances: u32 = runs.iter().map(|run| run.count).sum();
        use openbve_rhi::profile::Pass;
        encoder.mark(Pass::Visibility);
        let PreparedVisibility { job, layout } = match prepared {
            Some(done) => done,
            None => self
                .visibility_job(camera, atlas.indices.size_bytes() / 4)?
                .run(draws, instances)?,
        };
        let history = self
            .last
            .as_ref()
            .filter(|h| self.history_valid && h.view.extent == camera.extent);
        let phase = if history.is_some() { self.phase } else { 0 };
        let (view, previous) = (job.view, job.previous);
        let [w, h] = camera.extent;
        let n = w * h;
        self.candidates = job.candidates;
        self.transforms = job.transforms;
        let transforms = &self.transforms;
        let mut data = job.input_words;
        let mut words = layout.words;
        let base = data.len();
        const FRAME_WORDS: u32 = 85;
        // Reserve the common case in one growth. Visibility produces a
        // tightly sized header, then draw records, two transforms per draw
        // and lighting data would otherwise repeatedly copy that header.
        let extra = FRAME_WORDS as usize + draws.len() * (5 + MATERIAL_WORDS + 32);
        let light = if lighting.is_some() {
            // Lighting header (72 words), material hints, roughness and initial grid space.
            132 + 2 * draws.len()
        } else {
            0
        };
        data.try_reserve(extra + light)
            .map_err(|_| Invalid("frame input allocation"))?;
        data.resize(base + FRAME_WORDS as usize, 0);
        data[base + 22] = self.coverage_samples;
        let debug = self.diagnostics;
        let pick = debug
            .pick
            .filter(|&[x, y]| x < w && y < h)
            .map(|[x, y]| y * w + x);
        // 48..52 are read-only. The sole selected pixel owns 53..55.
        let diagnostic = debug.capture.unwrap_or(debug.aov);
        data[base + 48] = diagnostic as u32;
        data[base + 57] = u32::from(debug.capture.is_none() && debug.aov != Aov::Final);
        data[base + 49] = debug.mip_bias.exp2().to_bits();
        data[base + 50] = debug.anisotropy.min(16).into();
        data[base + 51] = pick.unwrap_or(u32::MAX);
        data[base + 52] = u32::from(debug.capsule_fit)
            | (u32::from(if debug.anisotropy == 0 {
                debug.native_anisotropy
            } else {
                0
            }) << 8);
        // NewRenderer.cs renders the interior in its own projection.
        // 58..65 are shared by the WGSL and DXR inline lighting paths.
        let shadow = debug.shadows.unwrap_or_default();
        data[base + 68..base + 74].copy_from_slice(&[
            u32::from(shadow.count.clamp(1, 4)),
            shadow.strength.to_bits(),
            shadow.bias.to_bits(),
            shadow.normal.to_bits(),
            shadow.filter.to_bits(),
            u32::from(shadow.cull),
        ]);
        let q = debug.rays;
        data[base + 58] = u32::from(q.is_none_or(|v| v.sun));
        data[base + 59] = q.map_or(0, |v| v.layers.into());
        data[base + 60] = q.map_or(1, |v| v.ao.into());
        data[base + 61] = q.map_or(3, |v| v.gi.into());
        data[base + 62] = q.map_or(3, |v| v.bounces.into());
        data[base + 63] = q.map_or(1, |v| v.samples.into());
        data[base + 64] = q.map_or(1e6_f32, |v| v.reach).to_bits();
        data[base + 65] = q.map_or(0.45, |v| v.reflection).to_bits();
        // Keep the cab on native pixel centres while the world jitters.
        // Preserve the previous jitter for the motion-vector convention.
        let cab_start = lighting
            .as_ref()
            .and_then(|plan| plan.environment)
            .map_or(draws.len(), |env| env.cab_start.min(draws.len()));
        data[base + 28] = cab_start as u32;
        if cab_start < draws.len() {
            let mut cab_projection = camera.projection;
            if debug.cab_near > 0. && cab_projection.z_axis.w != 0. {
                cab_projection.w_axis.z = debug.cab_near * (1. - cab_projection.z_axis.z);
            }
            let cab_vp = cab_projection
                * view
                    .origin
                    .view_matrix(camera.eye.position, camera.eye.orientation);
            data[base + 29..base + 45].copy_from_slice(&cab_vp.to_cols_array().map(f32::to_bits));
            data[base + 45..base + 47]
                .copy_from_slice(&previous.jitter.to_array().map(f32::to_bits));
        }
        allocate(&mut words, FRAME_WORDS)?;
        // Keep geometry and ray masks in stable subranges of each in-flight
        // frame. Draw counts change as the train moves. Pad the dynamic prefix
        // independently, then populate each immutable range once per page.
        if identity.is_some() && !self.presentation.is_empty() {
            words = words.next_multiple_of(1 << 20);
        }
        let resident = identity.map(|id| (id, words));
        let mut copies = Vec::new();
        let mut reserve = |buf, count: u32| {
            let dst = allocate(&mut words, count)?;
            copies.push((buf, dst, count));
            Ok::<_, RenderError>(dst)
        };
        let vertices = reserve(&atlas.vertices, atlas.vertices.size_bytes() / 4)?;
        let indices = reserve(&atlas.indices, atlas.indices.size_bytes() / 4)?;
        let has_masks = lighting.is_some() && self.materials.masks.is_some();
        if lighting.is_some()
            && let Some(masks) = &self.materials.masks
        {
            data[base + 19] = reserve(masks, masks.size_bytes() / 4)?;
        }
        let spline_base = if let Some(buf) = &spline {
            reserve(buf, instances * 16)?
        } else {
            0
        };
        let mut offsets = Vec::new();
        for buf in mips {
            offsets.push(reserve(*buf, buf.size_bytes() / 4)?);
        }
        // Each draw references a current and previous model matrix. Spline
        // instances point directly at the GPU-generated table.
        let records = allocate(&mut words, draws.len() as u32 * 5)?;
        let table = data.len();
        data.resize(table + draws.len() * 5, 0);
        data[base + 17] = allocate(&mut words, (draws.len() * MATERIAL_WORDS) as u32)?;
        let materials = data.len();
        data.resize(materials + draws.len() * MATERIAL_WORDS, 0);
        encoder.mark(Pass::Raster);
        let mut last_matrices = None;
        for (i, (draw, &(now, old))) in draws.iter().zip(transforms.iter()).enumerate() {
            // Adjacent parts of an object share both rigid transforms.
            // Keep the meshlet and material IDs separate for cutout queries.
            let (matrix, old_offset) = if let Some((a, b, offsets)) = last_matrices
                && !matches!(draw.placement, Placement::Spline(_))
                && now == a
                && old == b
            {
                offsets
            } else {
                let matrix = if let Placement::Spline(id) = draw.placement {
                    spline_base + id * 16
                } else {
                    let offset = allocate(&mut words, 16)?;
                    data.extend(now.to_cols_array().map(f32::to_bits));
                    offset
                };
                let old_offset = allocate(&mut words, 16)?;
                data.extend(old.to_cols_array().map(f32::to_bits));
                let offsets = (matrix, old_offset);
                last_matrices = (!matches!(draw.placement, Placement::Spline(_)))
                    .then_some((now, old, offsets));
                offsets
            };
            let mip = match draw.mip {
                Some(k) => *offsets.get(k).ok_or(Invalid("mip index"))?,
                None => 0,
            };
            let (mut surface, mut state) = self.materials.pack(draw)?;
            if debug.force_mip0 {
                state[2] |= 128;
            }
            if debug.legacy_glow_fix
                && draw.material.is_some_and(|m| m.glow_sheet)
                && matches!(surface, Surface::Glass)
            {
                // Only the overlay receives this flag. Bits above 7 in state[2]
                // address the reflection tile, so keep that word intact.
                state[2] |= 8;
                state[7] = if debug.suppress_glow {
                    0x01000000
                } else {
                    0x02000000
                };
                surface = Surface::Glass;
            }
            if i >= cab_start {
                // Cab layers are pinned RGBA8. The overlay blend pass needs
                // fractional coverage even for binary-keyed source glyphs.
                state[2] |= 128;
                if matches!(surface, Surface::Cutout) {
                    surface = Surface::Glass;
                }
            }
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
        // One tile per raster workgroup. Distant track details should
        // not make three neighbouring workgroups scan the same list.
        // The shared spill pool lets a dense station or cab consume spare
        // capacity from sky tiles. Bound extra frame storage to 16 MiB.
        let tile_count = w.div_ceil(8) * h.div_ceil(8);
        let tiles = allocate(&mut words, tile_count * 130)?;
        let triangles: u32 = draws.iter().map(|d| d.meshlet.index_count / 3).sum();
        let spill_entries = triangles
            .saturating_sub(128)
            .min(1024)
            .saturating_mul(tile_count)
            .min(1 << 21);
        data[base + 20] = allocate(&mut words, spill_entries * 2)?;
        data[base + 21] = words;
        // One 64-byte clip record per binned triangle, shared by every
        // covered tile and both passes. Fall back to transforming in the
        // rasterizer once 16 MiB of records have been used.
        data[base + 23] = allocate(&mut words, triangles.min((1 << 18) - 1) * 16)?;
        data[base + 47] = data[base + 23];
        data[base + 24] = words;
        // Each visible triangle enqueues at most once per phase. The two
        // phases reuse scratch space, with independent counters at 26, 27.
        let wide_groups = if tile_count > 64 {
            triangles.min(4096)
        } else {
            0
        };
        data[base + 25] = allocate(&mut words, wide_groups * 16)?;
        let diagnostic_color = if diagnostic != Aov::Final {
            Some(allocate(&mut words, n)?)
        } else {
            None
        };
        data[base + 56] = diagnostic_color.unwrap_or_default();
        if history.is_some() && debug.aov == Aov::Final {
            data[base + 84] = debug.motion_blur.clamp(0., 1.).to_bits();
        }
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
            u32::from(history.is_some() && !debug.disable_taa && debug.aov == Aov::Final),
            delta.x.to_bits(),
            delta.y.to_bits(),
            spline_base,
            tile_count,
        ]);
        encoder.mark(Pass::Lighting);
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
        data[base + 78] = self.vehicle_start;
        let mut output = color;
        if let Some(([ow, oh], sharpness)) = self.upscale_target {
            if self.upscale.is_none() {
                self.upscale = Some(device.create_compute_pipeline(Shader::new(
                    include_str!("upscale.wgsl"),
                    "upscale",
                ))?);
            }
            output = allocate(
                &mut words,
                ow.checked_mul(oh).ok_or(Invalid("upscaled image size"))?,
            )?;
            data[base + 74..base + 78].copy_from_slice(&[ow, oh, output, u32::from(sharpness)]);
            // Accumulate subpixel information on the display grid. Copy only
            // from a compatible frame with valid motion and depth history.
            if data[base + 11] != 0
                && [ow, oh] != [w, h]
                && history.is_some_and(|last| last.upscale_extent == Some([ow, oh]))
            {
                data[base + 81] = allocate(&mut words, ow * oh)?;
                data[base + 82..base + 84]
                    .copy_from_slice(&view.jitter.to_array().map(f32::to_bits));
            }
        }
        // DX12 evaluates the vendor SDK during present. Keep a separate
        // native plane immediately after its output for the HUD compositor.
        let mut cab_plane = None;
        let tail = if self.presentation.is_empty() {
            0
        } else {
            let count = u32::try_from(self.presentation.len() + 1)
                .map_err(|_| Invalid("presentation metadata"))?;
            if let Some([ow, oh]) = self.vendor_output
                && self.upscale_target.is_none()
            {
                output = allocate(
                    &mut words,
                    ow.checked_mul(oh).ok_or(Invalid("vendor image size"))?,
                )?;
                if cab_start < draws.len() && debug.aov == Aov::Final && [ow, oh] != [w, h] {
                    let offset = allocate(&mut words, ow * oh)?;
                    cab_plane = Some(offset);
                    data[base + 74..base + 77].copy_from_slice(&[ow, oh, offset]);
                }
            }
            allocate(&mut words, count)?;
            allocate(&mut words, self.atlas.len_words())?;
            count
        };
        // Bit 31 in the presentation offset indicates a second image.
        // A u32 byte size limits storage word indices to the low 30 bits.
        let display = [data[base + 74], data[base + 75]];
        let cab_replay = (cab_start < draws.len()
            && output != color
            && debug.aov == Aov::Final
            && !display.contains(&0)
            && display != [w, h])
        .then_some((layout.words + 18, display));
        // Ping-pong storage retains the previous image until all three
        // history copies finish. Upload only transforms and draw metadata.
        // Drop an undersized spare before allocating its replacement.
        let spare = self.spare.take();
        let buffer = if let Some(old) = spare.filter(|old| old.buffer.size_bytes() / 4 >= words) {
            if let (Some((prev, at)), Some((id, start))) = (&old.resident, &resident)
                && std::sync::Arc::ptr_eq(prev, id)
                && at == start
            {
                copies.drain(..2 + usize::from(has_masks));
            }
            old.buffer
        } else {
            // Desktop HUD text, cab draws and the optional native cab plane
            // vary between views. Reserve room for F2 <-> F1 switches so
            // camera changes reuse the already-resident ping-pong buffers.
            let words = if tail != 0 {
                let cab_reserve = if cab_plane.is_none()
                    && self.upscale_target.is_none()
                    && let Some([ow, oh]) = self.vendor_output
                    && [ow, oh] != [w, h]
                {
                    ow.saturating_mul(oh)
                } else {
                    0
                };
                words
                    .saturating_add(cab_reserve)
                    .saturating_add(4 * 1024 * 1024)
                    .min(u32::MAX / 4)
            } else {
                words
            };
            device.create_zeroed_storage(words)?
        };
        encoder.mark(Pass::Upload);
        let input = device.create_buffer(BufferKind::Storage, &data)?;
        if tail != 0 {
            self.presentation
                .push(output | (u32::from(cab_plane.is_some()) << 31));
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
            if let Some(last) = history {
                if let Some((src, dst, count)) = l.copy {
                    encoder.copy_words(&last.buffer, src, &buffer, dst, count)?;
                }
                if let Some((src, dst, count)) = l.exposure_copy {
                    encoder.copy_words(&last.buffer, src, &buffer, dst, count)?;
                }
            }
        }
        for (src, dst, count) in copies {
            encoder.copy_words(src, 0, &buffer, dst, count)?;
        }
        if let Some(last) = history {
            if data[base + 81] != 0 {
                encoder.copy_words(
                    &last.buffer,
                    last.output,
                    &buffer,
                    data[base + 81],
                    display[0] * display[1],
                )?;
            }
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
        encoder.mark(Pass::Visibility);
        self.culler.early(&mut encoder, &buffer, &layout)?;
        let count = (draws.len() as u32).max(1);
        let meshlets = [count.min(65535), count.div_ceil(65535), 1];
        encoder.mark(Pass::Raster);
        encoder.dispatch(&self.bin_early, &buffer, meshlets)?;
        if wide_groups != 0 {
            encoder.dispatch(&self.bin_wide, &buffer, [wide_groups, 1, 1])?;
        }
        let raster = self.materials.pipeline(device)?;
        encoder.dispatch(raster, &buffer, groups)?;
        encoder.mark(Pass::Visibility);
        self.culler.late(&mut encoder, &buffer, &layout)?;
        encoder.mark(Pass::Raster);
        encoder.dispatch(&self.bin_late, &buffer, meshlets)?;
        if wide_groups != 0 {
            encoder.dispatch(&self.bin_wide, &buffer, [wide_groups, 1, 1])?;
        }
        encoder.dispatch(raster, &buffer, groups)?;
        encoder.mark(Pass::Lighting);
        let rr = lighting.as_ref().is_some_and(|plan| plan.rr);
        if let Some(plan) = lighting {
            encoder = plan.execute(device, encoder, &buffer, groups, draws.len() as u32)?;
        }
        encoder.mark(Pass::Resolve);
        if !rr {
            encoder.dispatch(&self.taa, &buffer, groups)?;
            if let (Some(kernel), Some(([ow, oh], _))) = (&self.upscale, self.upscale_target) {
                encoder.dispatch(kernel, &buffer, [ow.div_ceil(8), oh.div_ceil(8), 1])?;
            }
        }
        if let Some((phase, [ow, oh])) = cab_replay {
            // Phase two shares the original bins and material descriptors.
            // No extra submission or CPU readback is needed.
            let marker = device.create_buffer(
                BufferKind::Storage,
                &[if cab_plane.is_some() { 3 } else { 2 }],
            )?;
            encoder.mark(Pass::Ui);
            encoder.copy_words(&marker, 0, &buffer, phase, 1)?;
            encoder.dispatch(raster, &buffer, [ow.div_ceil(8), oh.div_ceil(8), 1])?;
        }
        device.queue().submit(encoder)?;
        self.input_words = data;
        self.phase = (phase + 1) % 16;
        let reset_history = history.is_none();
        self.history_valid = debug.aov == Aov::Final;
        self.spare = self.last.take();
        Ok(self.last.insert(Frame {
            resident,
            buffer,
            raw,
            color,
            output,
            view,
            depth: layout.current_depth,
            motion,
            nearest,
            reset_history,
            cab_plane,
            upscale_extent: self.upscale_target.map(|x| x.0),
            pick,
            diagnostic_color,
            lighting: lit.as_ref().and_then(|l| l.history),
            exposure_state: lit.as_ref().and_then(|l| l.exposure_state),
            lights: lit.map(|l| l.lights).unwrap_or_default(),
        }))
    }
}

pub(crate) struct FrameScene<'a, D: Device> {
    pub prepared: Option<PreparedVisibility>,
    pub identity: Option<std::sync::Arc<()>>,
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
