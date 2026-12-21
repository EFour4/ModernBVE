use crate::{graph, shader};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, RhiError>;

#[derive(Debug, Error)]
pub enum RhiError {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[error("audio output unavailable: {0}")]
    Audio(String),
    #[error("graphics adapter unavailable: {0}")]
    Unavailable(String),
    #[error("inline ray queries are unsupported on this adapter")]
    UnsupportedRayTracing,
    #[error(transparent)]
    Alloc(#[from] gpu_allocator::AllocationError),
    #[error("Vulkan driver error: {0}")]
    Vulkan(#[from] ash::vk::Result),
    #[error(transparent)]
    Graph(#[from] graph::GraphError),
    #[error(transparent)]
    Shader(#[from] shader::ShaderError),
    #[error("shader compilation failed: {0}")]
    Compile(String),
    #[error("resource or command stream belongs to another device")]
    WrongDevice,
    #[error("invalid RHI operation: {0}")]
    Invalid(&'static str),
    #[error("graphics driver error: {0}")]
    Driver(&'static str),
    #[cfg(windows)]
    #[error(transparent)]
    Native(#[from] windows::core::Error),
}

/// Immutable presentation and material sampling choices for one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphicsSettings {
    pub vsync: bool,
    /// 0 or 1 selects trilinear filtering. Larger values request up to 16x
    /// anisotropy, subject to the physical device's sampler limits.
    pub anisotropy: u8,
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            vsync: false,
            anisotropy: 16,
        }
    }
}

impl GraphicsSettings {
    pub(crate) fn sampler_level(self) -> u8 {
        self.anisotropy.clamp(1, 16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterPreference {
    /// Try hardware first and fall back to software.
    Auto,
    Hardware,
    /// Zero-based index among physical GPUs in backend preference order.
    HardwareIndex(u32),
    Warp,
    /// Request a CPU driver (WARP on Direct3D).
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adapter {
    Hardware,
    Warp,
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureLevel {
    Fl11_0,
    Fl11_1,
    Fl12_0,
    Fl12_1,
    Fl12_2,
    Vulkan13,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RayTracingTier {
    Unsupported,
    InlineRayQuery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub adapter: Adapter,
    pub feature_level: FeatureLevel,
    pub ray_tracing: RayTracingTier,
    pub compute: bool,
    pub indexed_indirect: bool,
    pub bindless: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Index,
    Storage,
    /// Packed five-word records. Also writable by compute shaders.
    Indirect,
}

/// Layout shared by D3D DrawIndexedInstancedIndirect and Vulkan indexed draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexedIndirect {
    pub index_count: u32,
    pub instance_count: u32,
    pub first_index: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

impl IndexedIndirect {
    pub const WORDS: usize = 5;
    pub const fn words(self) -> [u32; Self::WORDS] {
        [
            self.index_count,
            self.instance_count,
            self.first_index,
            self.base_vertex as u32,
            self.first_instance,
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    Rgba8Unorm,
    Depth32Float,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipelineKind {
    Render,
    Compute,
}

#[derive(Clone, Copy, Debug)]
pub struct Shader<'a> {
    pub wgsl: &'a str,
    pub entry: &'a str,
}

impl<'a> Shader<'a> {
    pub const fn new(wgsl: &'a str, entry: &'a str) -> Self {
        Self { wgsl, entry }
    }
}

pub trait Buffer {
    fn kind(&self) -> BufferKind;
    fn size_bytes(&self) -> u32;
}

pub trait Texture {
    fn format(&self) -> TextureFormat;
    fn extent(&self) -> [u32; 2];
}

pub trait Pipeline {
    fn kind(&self) -> PipelineKind;
}

/// Optional asynchronous material transfer. A pump grants one frame of work.
/// Dropping a transfer cancels it, even if no further frames are submitted.
pub trait ArrayStream<T> {
    fn pump(&mut self, bytes: u64) -> Result<Option<Vec<T>>>;
    fn remaining_bytes(&self) -> u64;
}

/// Shader precompilation and local driver PSO cache telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PipelineCacheStats {
    pub precompiled_shader_hits: u32,
    pub disk_shader_hits: u32,
    pub source_shader_compiles: u32,
    pub pso_hits: u32,
    pub pso_misses: u32,
    pub pso_invalidations: u32,
    pub pso_bytes: u64,
    pub init_ms: f64,
}

/// Associated types keep native handles within a single backend. Implementations
/// also check device identity when two adapters share a backend.
pub trait Device: Sized {
    /// Compile native bytecode without a device so a page loader can run off-thread.
    fn compile_material(_program: &MaterialProgram) -> Result<()> {
        Ok(())
    }
    type Uploaded;
    type Buffer: Buffer;
    type Texture: Texture;
    type Pipeline: Pipeline;
    type Encoder: CommandEncoder<Self>;
    type Queue: Queue<Self>;

    fn capabilities(&self) -> BackendCapabilities;
    fn adapter_info(&self) -> AdapterInfo;
    /// OS residency budget and engine-owned allocations, if the backend
    /// tracks them. Cheap enough to sample every few frames.
    fn memory_report(&self) -> Option<crate::MemoryReport> {
        None
    }
    /// Shader precompilation and local GPU driver PSO cache telemetry.
    fn pipeline_cache_stats(&self) -> PipelineCacheStats {
        let s = shader::stats_snapshot();
        PipelineCacheStats {
            precompiled_shader_hits: s.precompiled_hits,
            disk_shader_hits: s.disk_hits,
            source_shader_compiles: s.source_compiles,
            ..Default::default()
        }
    }
    /// Flush dirty driver PSO cache blobs atomically to disk after pipeline warmup.
    fn flush_pipeline_cache(&self) {}
    /// Active ReBAR / DX12 `GPU_UPLOAD` ring buffer mode and transfer counters.
    fn rebar_stats(&self) -> crate::RebarStats {
        crate::RebarStats {
            requested: crate::cache::config().rebar,
            ..Default::default()
        }
    }
    /// Immutable material images and the four wrap modes share this pipeline's
    /// lifetime. Dispatch supplies the mutable storage at binding zero.
    fn create_sampled_pipeline(
        &self,
        compute: Shader<'_>,
        images: &TextureArray,
    ) -> Result<Self::Pipeline> {
        self.create_material_pipeline(compute, std::slice::from_ref(images))
    }
    /// Bind up to sixteen arrays grouped by image dimensions. Register 1 is
    /// the first array, 2..5 are the wrap samplers and 6..20 are extra arrays.
    fn create_material_pipeline(
        &self,
        compute: Shader<'_>,
        images: &[TextureArray],
    ) -> Result<Self::Pipeline> {
        let program = MaterialProgram::new(compute, images.len())?;
        let uploaded = images
            .iter()
            .map(|array| self.upload_array(array))
            .collect::<Result<Vec<_>>>()?;
        self.bind_material(&program, uploaded)
    }
    /// The backend takes the source arrays only when it starts a worker.
    fn stream_arrays(
        &self,
        _images: &mut std::collections::VecDeque<TextureArray>,
    ) -> Result<Option<Box<dyn ArrayStream<Self::Uploaded>>>> {
        Ok(None)
    }
    fn uploads_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn upload_array(&self, image: &TextureArray) -> Result<Self::Uploaded> {
        image.validate()?;
        let mut target = None;
        Cursor::default().submit(self, image, &mut target, u64::MAX)?;
        target.ok_or(RhiError::Driver("missing native texture allocation"))
    }
    #[doc(hidden)]
    fn upload_part(&self, part: ArrayPart<'_, Self::Uploaded>) -> Result<()>;
    fn bind_material(
        &self,
        program: &MaterialProgram,
        arrays: Vec<Self::Uploaded>,
    ) -> Result<Self::Pipeline>;
    fn create_buffer(&self, kind: BufferKind, words: &[u32]) -> Result<Self::Buffer>;
    /// Allocate initialized storage without requiring the caller to stage
    /// a frame-sized CPU upload on devices with a native GPU clear.
    fn create_zeroed_storage(&self, words: u32) -> Result<Self::Buffer> {
        if words == 0 || words > u32::MAX / 4 {
            return Err(RhiError::Invalid("invalid storage size"));
        }
        let mut zeros = Vec::new();
        zeros
            .try_reserve_exact(words as usize)
            .map_err(|_| RhiError::Invalid("storage allocation"))?;
        zeros.resize(words as usize, 0);
        self.create_buffer(BufferKind::Storage, &zeros)
    }
    #[doc(hidden)]
    fn upload_words(&self, part: BufferPart<'_, Self::Buffer>) -> Result<()>;
    /// Upload one batch in draw order. Records share the same index buffer
    /// and pipeline. Compute passes can update their counts before a draw.
    fn create_indirect_batch(&self, draws: &[IndexedIndirect]) -> Result<Self::Buffer> {
        if draws.is_empty() || draws.len() > u32::MAX as usize / (IndexedIndirect::WORDS * 4) {
            return Err(RhiError::Invalid("invalid indirect batch length"));
        }
        let words: Vec<_> = draws
            .iter()
            .copied()
            .flat_map(IndexedIndirect::words)
            .collect();
        self.create_buffer(BufferKind::Indirect, &words)
    }
    fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Self::Texture>;
    /// The baseline graphics layout uses only built-in vertex and instance
    /// inputs, with no resource bindings and one RGBA8 output.
    fn create_render_pipeline(
        &self,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Self::Pipeline>;
    fn create_compute_pipeline(&self, compute: Shader<'_>) -> Result<Self::Pipeline>;
    fn create_encoder(&self) -> Self::Encoder;
    fn queue(&self) -> Self::Queue;
}

/// Recorded commands retain their resources until submission.
pub trait CommandEncoder<D: Device> {
    fn mark(&mut self, pass: crate::profile::Pass) {
        crate::profile::switch(pass);
    }
    /// Copy a nonempty range between distinct allocations. All offsets and
    /// the length are in 32-bit words, as for Device::create_buffer.
    fn copy_words(
        &mut self,
        source: &D::Buffer,
        from: u32,
        destination: &D::Buffer,
        to: u32,
        count: u32,
    ) -> Result<()>;

    /// Bind a single writable storage buffer at group 0, binding 0.
    fn dispatch(
        &mut self,
        pipeline: &D::Pipeline,
        storage: &D::Buffer,
        groups: [u32; 3],
    ) -> Result<()>;

    /// Clear to transparent black and depth 0, then draw every argument record
    /// as an indexed triangle list using Reverse-Z (greater or equal). Vertex
    /// shaders fetch by vertex and instance ID. Clip depth is in [0, 1].
    fn draw_indexed_indirect(
        &mut self,
        pipeline: &D::Pipeline,
        color: &D::Texture,
        depth: &D::Texture,
        indices: &D::Buffer,
        arguments: &D::Buffer,
    ) -> Result<()>;
}

/// A GPU-produced count limits the number of packed records consumed.
pub trait CountedEncoder<D: Device>: CommandEncoder<D> {
    /// Like draw_indexed_indirect, with the draw count taken from word zero
    /// of a storage buffer and clamped to the argument buffer capacity.
    fn draw_indexed_indirect_count(
        &mut self,
        pipeline: &D::Pipeline,
        color: &D::Texture,
        depth: &D::Texture,
        indices: &D::Buffer,
        arguments: &D::Buffer,
        count: &D::Buffer,
    ) -> Result<()>;
}

/// A row-major affine object-to-world transform, a 24-bit shader-visible
/// instance ID, and the visibility mask used for ray intersection tests.
pub struct Instance<'a, B> {
    pub blas: &'a B,
    pub transform: [[f32; 4]; 3],
    pub id: u32,
    pub mask: u8,
}

/// A small immutable indexed triangle meshlet for page prewarming.
pub struct BlasInput<'a> {
    pub vertices: &'a [[f32; 3]],
    pub indices: &'a [u32],
    pub opaque: bool,
}

/// Native acceleration structures for the inline ray query tier. A TLAS
/// retains each referenced BLAS even when the caller drops its handles.
pub trait AccelerationDevice: Device {
    /// Prepare the inline query PSO before entering the driving loop.
    fn prepare_rays(&self) -> Result<()> {
        Ok(())
    }
    type Blas;
    type Tlas;

    /// Build opaque indexed triangles from tightly packed XYZ positions.
    fn build_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas>;
    /// Queue a fixed route BLAS, retaining build inputs until GPU retirement.
    /// Nonopaque meshes use the renderer's per-draw UV and alpha mask table.
    fn enqueue_blas(
        &self,
        _vertices: &[[f32; 3]],
        _indices: &[u32],
        _opaque: bool,
    ) -> Result<Self::Blas> {
        Err(RhiError::UnsupportedRayTracing)
    }
    /// Queue a frame's batch in input order. Some backends share a single
    /// upload, scratch allocation and command list across all inputs.
    fn enqueue_batch(&self, meshes: &[BlasInput<'_>]) -> Result<Vec<Self::Blas>> {
        meshes
            .iter()
            .map(|m| self.enqueue_blas(m.vertices, m.indices, m.opaque))
            .collect()
    }
    /// Immutable route geometry. Compact on the GPU before first use.
    fn build_streamed_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas>;
    /// Retire completed async builds without waiting on the queue.
    fn poll_blas(&self, _blas: &Self::Blas) -> Result<bool> {
        Ok(true)
    }
    fn build_dynamic_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas>;
    /// Refit with an unchanged vertex count and index topology.
    fn update_blas(
        &self,
        blas: &mut Self::Blas,
        vertices: &[[f32; 3]],
        indices: &[u32],
    ) -> Result<()>;
    fn build_tlas(&self, instances: &[Instance<'_, Self::Blas>]) -> Result<Self::Tlas>;
    /// Dispatch 8x8 tiles. Storage words 1,2 specify the pixel extent, 14
    /// the rays per pixel and 15 the first ray word. Each row-major ray is
    /// (origin.xyz, tmin, direction.xyz, tmax). The first three words become
    /// (instance ID or u32::MAX, distance as f32 bits, primitive ID). Empty intervals miss.
    fn trace_rays(&self, tlas: &Self::Tlas, storage: &Self::Buffer, groups: [u32; 3])
    -> Result<()>;
}

pub trait Queue<D: Device> {
    fn submit(&self, encoder: D::Encoder) -> Result<()>;
    /// Synchronous staging copy ordered after earlier submissions.
    fn read_buffer(&self, buffer: &D::Buffer) -> Result<Vec<u32>>;
    /// Tightly packed rows, top to bottom. Depth texels are little-endian f32.
    fn read_texture(&self, texture: &D::Texture) -> Result<Vec<u8>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    pub hardware: crate::HardwareCapabilities,
    pub name: String,
    pub driver: String,
    /// Dedicated video memory, or the device-local heap on Vulkan.
    /// Zero denotes an adapter with no reported dedicated memory.
    pub vram_bytes: u64,
    /// Whether the requested native debug or validation layer is active.
    pub validation: bool,
}

/// Validated on a worker before allocating native pipeline objects.
pub struct MaterialProgram {
    #[cfg(windows)]
    pub(crate) sm5: std::cell::OnceCell<Vec<u8>>,
    #[cfg(windows)]
    pub(crate) dxil: std::cell::OnceCell<Vec<u8>>,
    pub(crate) spirv: std::cell::OnceCell<(Vec<u32>, [u32; 3])>,
    pub(crate) translation: std::cell::OnceCell<shader::Translation>,
    pub(crate) wgsl: String,
    pub(crate) entry: String,
    count: usize,
}
impl MaterialProgram {
    pub fn new(shader: Shader<'_>, count: usize) -> Result<Self> {
        if !(1..=crate::MATERIAL_REGISTERS.len()).contains(&count) {
            return Err(RhiError::Invalid("expected one to sixteen material arrays"));
        }
        let program = Self {
            #[cfg(windows)]
            sm5: Default::default(),
            #[cfg(windows)]
            dxil: Default::default(),
            spirv: Default::default(),
            translation: Default::default(),
            wgsl: shader.wgsl.to_owned(),
            entry: shader.entry.into(),
            count,
        };
        // Fast path: if offline/disk precompiled SPIR-V matches the exact WGSL digest
        // and carries the expected bindings, skip Naga WGSL translation completely.
        if let Some(cached) = shader::precompiled::lookup(
            shader::precompiled::TargetFormat::Spirv,
            shader::ShaderKind::Sampled,
            shader::Stage::Compute,
            shader.entry,
            shader.wgsl,
        ) && let Some((words, wg, bindings)) = cached.into_spirv_words()
            && crate::validate::sampled_bindings_match(&bindings, count)
        {
            let _ = program.spirv.set((words, wg));
            return Ok(program);
        }
        let translated = crate::validate::sampled(shader, count)?;
        let _ = program
            .spirv
            .set((translated.spirv.clone(), translated.workgroup_size));
        let _ = program.translation.set(translated);
        Ok(program)
    }
    pub(crate) fn ensure_translation(&self) -> Result<&shader::Translation> {
        if let Some(tr) = self.translation.get() {
            return Ok(tr);
        }
        let tr = crate::validate::sampled(Shader::new(&self.wgsl, &self.entry), self.count)?;
        let _ = self.translation.set(tr);
        self.translation
            .get()
            .ok_or(RhiError::Driver("missing material translation"))
    }
    pub(crate) fn check(&self, len: usize) -> Result<()> {
        if len != self.count {
            return Err(RhiError::Invalid("wrong number of material arrays"));
        }
        Ok(())
    }
}

/// RGBA8 UNORM. Each layer contains its tightly packed mip chain, largest
/// level first. Dimensions halve independently and never fall below one.
#[derive(Debug)]
pub struct TextureArray {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub mip_levels: u32,
    pub rgba: Vec<u8>,
}

impl TextureArray {
    pub fn validate(&self) -> Result<()> {
        crate::validate::texture(self.width, self.height)?;
        if !(1..=2048).contains(&self.layers)
            || !(1..=self.width.max(self.height).ilog2() + 1).contains(&self.mip_levels)
        {
            return Err(RhiError::Invalid("invalid texture layer or mip count"));
        }
        let texels: u64 = (0..self.mip_levels)
            .map(|level| {
                u64::from((self.width >> level).max(1)) * u64::from((self.height >> level).max(1))
            })
            .sum();
        if texels * 4 * u64::from(self.layers) != self.rgba.len() as u64 {
            return Err(RhiError::Invalid("invalid texture array byte count"));
        }
        Ok(())
    }
}

/// Keeps an incomplete upload private until the entire buffer is initialized.
pub struct BufferUpload<T> {
    offset: usize,
    target: Option<T>,
}
impl<T> Default for BufferUpload<T> {
    fn default() -> Self {
        Self {
            offset: 0,
            target: None,
        }
    }
}
#[doc(hidden)]
pub struct BufferPart<'a, T> {
    pub(crate) target: &'a mut Option<T>,
    pub(crate) kind: BufferKind,
    pub(crate) bytes: u32,
    pub(crate) at: u32,
    pub(crate) words: &'a [u32],
}
impl<T: Buffer> BufferUpload<T> {
    pub fn sent(&self) -> u64 {
        self.offset as u64 * 4
    }
    pub fn advance<D: Device<Buffer = T>>(
        &mut self,
        device: &D,
        kind: BufferKind,
        words: &[u32],
        budget: &mut u64,
    ) -> Result<Option<T>> {
        let bytes = crate::validate::buffer(kind, words)?;
        if self.offset >= words.len()
            || (self.offset != 0 && self.target.is_none())
            || self
                .target
                .as_ref()
                .is_some_and(|t| t.kind() != kind || t.size_bytes() != bytes)
        {
            return Err(RhiError::Invalid("changed buffer during transfer"));
        }
        if *budget < 4 {
            return Ok(None);
        }
        let n = (words.len() - self.offset).min(usize::try_from(*budget / 4).unwrap_or(usize::MAX));
        if n == words.len() && (*budget == u64::MAX || kind == BufferKind::Indirect) {
            let ready = device.create_buffer(kind, words)?;
            self.offset = n;
            *budget -= u64::from(bytes);
            return Ok(Some(ready));
        }
        if kind == BufferKind::Indirect {
            return Err(RhiError::Invalid("cannot split indirect upload"));
        }
        device.upload_words(BufferPart {
            target: &mut self.target,
            kind,
            bytes,
            at: self.offset as u32 * 4,
            words: &words[self.offset..self.offset + n],
        })?;
        self.offset += n;
        *budget -= n as u64 * 4;
        Ok(if self.offset == words.len() {
            self.target.take()
        } else {
            None
        })
    }
}

/// A validated transfer owns its source and native destination until all
/// layers and mips are accounted for. Incomplete images cannot be bound.
pub struct ArrayUpload<T> {
    image: TextureArray,
    cursor: Cursor,
    target: Option<T>,
}
impl<T> ArrayUpload<T> {
    pub fn into_source(self) -> TextureArray {
        self.image
    }
    pub fn new(image: TextureArray) -> Result<Self> {
        image.validate()?;
        Ok(Self {
            image,
            cursor: Cursor::default(),
            target: None,
        })
    }
    pub fn remaining_bytes(&self) -> u64 {
        (self.image.rgba.len() - self.cursor.offset) as u64
    }
    pub fn advance<D: Device<Uploaded = T>>(
        &mut self,
        device: &D,
        budget: u64,
    ) -> Result<Option<T>> {
        if self.remaining_bytes() == 0 {
            return Err(RhiError::Invalid("finished texture upload"));
        }
        if budget > 0 {
            self.cursor
                .submit(device, &self.image, &mut self.target, budget)?;
            if self.remaining_bytes() == 0 {
                return self
                    .target
                    .take()
                    .map(Some)
                    .ok_or(RhiError::Driver("missing texture allocation"));
            }
        }
        Ok(None)
    }
}

#[derive(Default, Clone, Copy)]
struct Cursor {
    offset: usize,
    sub: u32,
    y: u32,
}
pub(crate) struct Rows {
    pub sub: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub offset: usize,
}
#[doc(hidden)]
pub struct ArrayPart<'a, T> {
    pub(crate) image: &'a TextureArray,
    pub(crate) target: &'a mut Option<T>,
    pub(crate) data: &'a [u8],
    pub(crate) regions: Vec<Rows>,
    pub(crate) last: bool,
}
impl Cursor {
    fn submit<D: Device>(
        &mut self,
        device: &D,
        image: &TextureArray,
        target: &mut Option<D::Uploaded>,
        budget: u64,
    ) -> Result<()> {
        let mut regions = Vec::new();
        let mut next = *self;
        let end = self
            .offset
            .saturating_add(usize::try_from(budget).unwrap_or(usize::MAX))
            .min(image.rgba.len());
        while next.offset < end {
            let mip = next.sub % image.mip_levels;
            let width = (image.width >> mip).max(1);
            let height = (image.height >> mip).max(1);
            let pitch = width as usize * 4;
            // A complete row is the minimum unit of progress.
            let rows = ((end - next.offset) / pitch)
                .max(usize::from(regions.is_empty()))
                .min((height - next.y) as usize) as u32;
            if rows == 0 {
                break;
            }
            regions.push(Rows {
                sub: next.sub,
                y: next.y,
                width,
                height: rows,
                offset: next.offset - self.offset,
            });
            next.offset += pitch * rows as usize;
            next.y += rows;
            if next.y == height {
                next.sub += 1;
                next.y = 0;
            }
        }
        device.upload_part(ArrayPart {
            image,
            target,
            regions,
            last: next.offset == image.rgba.len(),
            data: &image.rgba[self.offset..next.offset],
        })?;
        *self = next;
        Ok(())
    }
}

/// Retains ownership of the native window until all swapchain resources
/// have been released. Handle acquisition and use stay on the GUI thread.
#[cfg(windows)]
#[derive(Clone)]
pub struct WindowHandle {
    pub(crate) hwnd: std::num::NonZeroIsize,
    pub(crate) hinstance: Option<std::num::NonZeroIsize>,
    _owner: std::sync::Arc<dyn raw_window_handle::HasWindowHandle>,
}

#[cfg(windows)]
impl WindowHandle {
    pub fn new(window: std::sync::Arc<dyn raw_window_handle::HasWindowHandle>) -> Result<Self> {
        let handle = window
            .window_handle()
            .map_err(|_| RhiError::Invalid("window unavailable"))?;
        let raw_window_handle::RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return Err(RhiError::Invalid("expected Win32 window"));
        };
        Ok(Self {
            hwnd: raw.hwnd,
            hinstance: raw.hinstance,
            _owner: window,
        })
    }
}

/// Both handles refer to the same live window and stay confined to its GUI thread.
#[cfg(not(windows))]
#[derive(Clone)]
pub struct WindowHandle {
    pub(crate) raw: raw_window_handle::RawWindowHandle,
    #[cfg(target_os = "linux")]
    pub(crate) display: raw_window_handle::RawDisplayHandle,
    _owner: std::sync::Arc<dyn raw_window_handle::HasWindowHandle>,
}

#[cfg(not(windows))]
impl WindowHandle {
    pub fn new<W>(window: std::sync::Arc<W>) -> Result<Self>
    where
        W: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle + 'static,
    {
        Ok(Self {
            raw: window
                .window_handle()
                .map_err(|_| RhiError::Invalid("window unavailable"))?
                .as_raw(),
            #[cfg(target_os = "linux")]
            display: window
                .display_handle()
                .map_err(|_| RhiError::Invalid("display unavailable"))?
                .as_raw(),
            _owner: window,
        })
    }
}

pub trait PresentDevice: Device {
    /// Called between frames, after the old presentation proxy and its submissions retire.
    fn switch_temporal(&self, next: crate::TemporalOptions) -> Result<()> {
        if next.enabled() {
            return Err(RhiError::Unavailable(
                "No vendor temporal bridge on this backend".into(),
            ));
        }
        Ok(())
    }
    fn profile_frame(&self, _frame: u64) -> Result<Option<(u64, crate::profile::Times)>> {
        Ok(None)
    }
    type Swapchain;
    /// Frames reported by a generation provider for the last present.
    /// Zero when the provider does not expose an actual present count.
    fn vendor_presents(&self) -> u32 {
        0
    }
    fn begin_simulation(&self) -> Result<()> {
        Ok(())
    }
    fn begin_render(&self) -> Result<()> {
        Ok(())
    }
    fn create_temporal_chain(
        &self,
        _window: WindowHandle,
        _fragment: Shader<'static>,
        _options: crate::TemporalOptions,
    ) -> Result<Self::Swapchain> {
        Err(RhiError::Invalid(
            "vendor temporal rendering requires Windows DirectX 12",
        ))
    }
    fn reconstruct(
        &self,
        _chain: &mut Self::Swapchain,
        _buffer: &Self::Buffer,
        _frame: &crate::TemporalFrame,
    ) -> Result<()> {
        Err(RhiError::Invalid("reconstruction unavailable"))
    }
    /// The fragment shader receives pixel coordinates via builtin(position)
    /// and reads the renderer's storage buffer at group zero, binding zero.
    fn create_swapchain(
        &self,
        window: WindowHandle,
        fragment: Shader<'static>,
    ) -> Result<Self::Swapchain>;
    /// Draw directly into the current swapchain image, without a staging image.
    fn present(
        &self,
        chain: &mut Self::Swapchain,
        buffer: &Self::Buffer,
        extent: [u32; 2],
    ) -> Result<()>;
}

#[cfg(test)]
mod texture_layout_tests {
    use super::*;
    #[test]
    fn each_odd_layer_has_a_complete_packed_mip_tail() -> Result<()> {
        let mut image = TextureArray {
            width: 5,
            height: 3,
            layers: 2,
            mip_levels: 3,
            rgba: vec![0; 2 * 4 * (15 + 2 + 1)],
        };
        image.validate()?;
        image.rgba.pop();
        assert!(image.validate().is_err());
        image.rgba.push(0);
        image.mip_levels = 4;
        assert!(image.validate().is_err());
        image.mip_levels = 3;
        image.layers = 0;
        assert!(image.validate().is_err());
        Ok(())
    }
}
