//! Direct3D 12. One direct queue and a timeline fence keep placed
//! allocations, command storage and descriptor slots live through execution.
//! Rc confines all queue and descriptor mutations to the owning thread.
mod commands;
mod pipeline;
mod present;
pub use present::Dx12Swapchain;
mod pso;
mod ray;
mod rebar;
mod resources;
mod stream;
mod temporal;
mod timestamps;
mod validation;

use crate::{
    Adapter, AdapterPreference, BackendCapabilities, Buffer, BufferKind, CommandEncoder,
    CountedEncoder, Device, FeatureLevel, IndexedIndirect, Pipeline, PipelineKind, Queue,
    RayTracingTier, Result, RhiError, Shader, Texture, TextureFormat, validate,
};
use gpu_allocator::d3d12 as ga;
use std::{
    cell::{Cell, RefCell},
    mem::ManuallyDrop,
    rc::Rc,
};
use windows::{
    Win32::Graphics::{
        Direct3D::*,
        Direct3D12::*,
        Dxgi::{Common::*, *},
    },
    core::Interface,
};

pub use commands::Dx12Encoder;
pub use pipeline::Dx12Pipeline;
pub use ray::{Dx12Blas, Dx12Tlas};
pub use resources::{Dx12Buffer, Dx12Texture};

pub struct Dx12Device(
    Rc<Native>,
    RefCell<stream::Transfers>,
    RefCell<Option<Rc<temporal::Session>>>,
    Rc<Frames>,
    // Keep Streamline bound while native or FSR owns the presentation path.
    RefCell<Option<temporal::Session>>,
);
pub struct Dx12Queue(Rc<Native>, Rc<Frames>);

// Keep this outside Native: the queued commands own references to Native.
// Only the interactive native renderer opts into overlap. A submission
// always retires before the encoder holding its descriptor and resource refs.
#[derive(Default)]
struct Frames {
    clears: RefCell<Vec<(Submission, Dx12Buffer, ID3D12DescriptorHeap)>>,
    clock: RefCell<timestamps::Clock>,
    active: Cell<bool>,
    pending: RefCell<std::collections::VecDeque<(Submission, Dx12Encoder)>>,
    inputs: RefCell<stream::Transfers>,
}

struct Native {
    resident: RefCell<Vec<std::sync::Weak<stream::Array>>>,
    timestamps: RefCell<std::rc::Weak<timestamps::Queries>>,
    settings: crate::GraphicsSettings,
    device: ID3D12Device,
    validation: Option<validation::Messages>,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    serial: Cell<u64>,
    allocator: RefCell<ga::Allocator>,
    views: ID3D12DescriptorHeap,
    free_slots: RefCell<Vec<u32>>,
    stride: u32,
    root: ID3D12RootSignature,
    signature: ID3D12CommandSignature,
    repack: std::cell::OnceCell<ID3D12PipelineState>,
    ray_pipeline: std::cell::OnceCell<ID3D12PipelineState>,
    material: RefCell<Option<(Vec<u8>, ID3D12PipelineState)>>,
    caps: BackendCapabilities,
    info: crate::AdapterInfo,
    // Loader queues share the tally but not the adapter interface.
    adapter: Option<IDXGIAdapter3>,
    tally: std::sync::Arc<crate::memory::Tally>,
    pso: Option<RefCell<pso::Dx12PsoCache>>,
    rebar: RefCell<Option<rebar::RebarRing>>,
    rebar_requested: crate::RebarMode,
}

fn output<T>(v: Option<T>) -> Result<T> {
    v.ok_or(RhiError::Driver("D3D12 returned no object"))
}

impl Dx12Device {
    /// Vendor identity before opening a Streamline session or creating any D3D device.
    pub fn identify(preference: AdapterPreference) -> Result<crate::AdapterInfo> {
        crate::dxgi::hardware(&crate::dxgi::factory()?, preference, |a| {
            crate::dxgi::info(a, false)
        })
    }
    pub fn with_temporal(
        preference: AdapterPreference,
        debug: bool,
        settings: crate::GraphicsSettings,
        options: crate::TemporalOptions,
    ) -> Result<Self> {
        let session = if options.enabled() {
            Some(Rc::new(temporal::Session::open(options)?))
        } else {
            None
        };
        let mut device = Self::new_with_settings(preference, debug, settings)?;
        device.2 = RefCell::new(session);
        Ok(device)
    }
    pub fn new(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, false, Default::default())
    }

    /// Opt into the process-wide D3D12 SDK debug layer and GPU validation.
    /// Call before creating any D3D12 devices. Missing Graphics Tools is
    /// supported for headless CI, and can be detected via validation_enabled.
    pub fn new_with_validation(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, true, Default::default())
    }

    pub fn validation_enabled(&self) -> bool {
        self.0.validation.is_some()
    }

    pub fn new_with_settings(
        preference: AdapterPreference,
        debug: bool,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        validation::initialize(debug)?;
        let factory = crate::dxgi::factory()?;
        if matches!(
            preference,
            AdapterPreference::Auto
                | AdapterPreference::Hardware
                | AdapterPreference::HardwareIndex(_)
        ) {
            let selected = crate::dxgi::hardware(&factory, preference, |a| {
                Self::open(a, Adapter::Hardware, settings)
            });
            if selected.is_ok() || preference != AdapterPreference::Auto {
                return selected;
            }
        }
        // SAFETY: WARP is explicitly requested through its IDXGIAdapter1 IID.
        let warp = unsafe { factory.EnumWarpAdapter()? };
        Self::open(&warp, Adapter::Warp, settings)
    }

    fn open(
        adapter: &IDXGIAdapter1,
        kind: Adapter,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        let mut result = None;
        // SAFETY: adapter remains live, output is an initialized COM slot.
        unsafe {
            D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut result)?;
        }
        let device: ID3D12Device = output(result)?;
        let mut caps = capabilities(&device, kind)?;
        let validation = validation::messages(&device)?;
        let mut info = crate::dxgi::info(adapter, validation.is_some())?;
        if !crate::hardware::can_trace(&info.name) {
            caps.ray_tracing = RayTracingTier::Unsupported;
        }
        info.hardware.hardware_rt = caps.ray_tracing == RayTracingTier::InlineRayQuery;
        info.hardware.bindless = caps.bindless;
        let mut wave = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        let mut upload = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
        // SAFETY: optional feature queries each receive their exact ABI record and size.
        unsafe {
            if device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS1,
                    (&raw mut wave).cast(),
                    size_of_val(&wave) as u32,
                )
                .is_ok()
            {
                info.hardware.wave = [wave.WaveLaneCountMin, wave.WaveLaneCountMax];
            }
            if device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS16,
                    (&raw mut upload).cast(),
                    size_of_val(&upload) as u32,
                )
                .is_ok()
                && upload.GPUUploadHeapSupported.as_bool()
            {
                info.hardware.gpu_upload_heap = true;
                info.hardware.host_visible_device_local_bytes = info.vram_bytes;
            }
        }
        Self::queue_context(
            device,
            caps,
            info,
            validation,
            settings,
            (adapter.cast::<IDXGIAdapter3>().ok(), Default::default()),
            true,
        )
    }

    // Each loader has its own queue, serial, descriptor heap and allocator.
    // Only the thread-safe ID3D12Device is shared between threads.
    fn queue_context(
        device: ID3D12Device,
        caps: BackendCapabilities,
        mut info: crate::AdapterInfo,
        validation: Option<validation::Messages>,
        settings: crate::GraphicsSettings,
        (adapter, tally): (Option<IDXGIAdapter3>, std::sync::Arc<crate::memory::Tally>),
        primary: bool,
    ) -> Result<Self> {
        let rebar_requested = crate::cache::config().rebar;
        let rebar_ring = if primary {
            let over_budget = adapter.as_ref().is_some_and(|a| {
                let mut report = crate::MemoryReport::default();
                crate::dxgi::query_memory(a, &mut report);
                report.over_budget()
            });
            let (mode, ring_bytes) =
                info.hardware
                    .resolve_rebar(caps.feature_level, rebar_requested, over_budget);
            if mode == crate::RebarUploadMode::Dx12GpuUpload {
                let ring = rebar::RebarRing::try_new(&device, ring_bytes, tally.clone())?;
                if ring.is_some() {
                    info.hardware.rebar_ring_bytes = ring_bytes;
                }
                ring
            } else {
                None
            }
        } else {
            None
        };
        let pso_cache = primary.then(|| RefCell::new(pso::Dx12PsoCache::open(&device, &info)));
        let allocator = ga::Allocator::new(&ga::AllocatorCreateDesc {
            device: ga::ID3D12DeviceVersion::Device(device.clone()),
            debug_settings: Default::default(),
            allocation_sizes: Default::default(),
        })?;
        let root = pipeline::root(&device, caps.bindless, settings)?;
        let arguments = [
            D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                    Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                        RootParameterIndex: 1,
                        DestOffsetIn32BitValues: 0,
                        Num32BitValuesToSet: 2,
                    },
                },
            },
            D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                ..Default::default()
            },
        ];
        let mut signature = None;
        const SLOTS: u32 = 4096;
        // SAFETY: signature writes two b0 constants before each indexed
        // draw, matching the seven-word records produced by repack.wgsl.
        let (queue, fence, views, stride) = unsafe {
            device.CreateCommandSignature(
                &D3D12_COMMAND_SIGNATURE_DESC {
                    ByteStride: ((IndexedIndirect::WORDS + 2) * 4) as u32,
                    NumArgumentDescs: arguments.len() as u32,
                    pArgumentDescs: arguments.as_ptr(),
                    NodeMask: 0,
                },
                &root,
                &mut signature,
            )?;
            let ty = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
            (
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })?,
                device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: ty,
                    NumDescriptors: SLOTS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                device.GetDescriptorHandleIncrementSize(ty),
            )
        };
        Ok(Self(
            Rc::new(Native {
                resident: Default::default(),
                timestamps: Default::default(),
                settings,
                info,
                validation,
                device,
                queue,
                fence,
                serial: Cell::new(0),
                allocator: RefCell::new(allocator),
                views,
                stride,
                free_slots: RefCell::new((0..SLOTS).rev().collect()),
                root,
                signature: output(signature)?,
                repack: Default::default(),
                ray_pipeline: Default::default(),
                material: Default::default(),
                caps,
                adapter,
                tally,
                pso: pso_cache,
                rebar: RefCell::new(rebar_ring),
                rebar_requested,
            }),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        ))
    }
}

fn capabilities(device: &ID3D12Device, adapter: Adapter) -> Result<BackendCapabilities> {
    let levels = [
        D3D_FEATURE_LEVEL_12_2,
        D3D_FEATURE_LEVEL_12_1,
        D3D_FEATURE_LEVEL_12_0,
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
    ];
    let mut fl = D3D12_FEATURE_DATA_FEATURE_LEVELS {
        NumFeatureLevels: levels.len() as u32,
        pFeatureLevelsRequested: levels.as_ptr(),
        ..Default::default()
    };
    let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL {
        HighestShaderModel: D3D_SHADER_MODEL_6_6,
    };
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    let mut dxr = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    // SAFETY: each feature's payload matches its ABI and size. The feature
    // level slice remains live for the duration of CheckFeatureSupport.
    let (sm66, inline) = unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FEATURE_LEVELS,
            (&raw mut fl).cast(),
            size_of_val(&fl) as u32,
        )?;
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of_val(&options) as u32,
        )?;
        let sm66 = device
            .CheckFeatureSupport(
                D3D12_FEATURE_SHADER_MODEL,
                (&raw mut sm).cast(),
                size_of_val(&sm) as u32,
            )
            .is_ok()
            && sm.HighestShaderModel.0 >= D3D_SHADER_MODEL_6_6.0;
        let inline = device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut dxr).cast(),
                size_of_val(&dxr) as u32,
            )
            .is_ok()
            && dxr.RaytracingTier.0 >= D3D12_RAYTRACING_TIER_1_1.0
            && device.cast::<ID3D12Device5>().is_ok();
        (sm66, inline)
    };
    let feature_level = match fl.MaxSupportedFeatureLevel {
        D3D_FEATURE_LEVEL_12_2 => FeatureLevel::Fl12_2,
        D3D_FEATURE_LEVEL_12_1 => FeatureLevel::Fl12_1,
        D3D_FEATURE_LEVEL_12_0 => FeatureLevel::Fl12_0,
        D3D_FEATURE_LEVEL_11_1 => FeatureLevel::Fl11_1,
        _ => FeatureLevel::Fl11_0,
    };
    if !sm66
        || (adapter == Adapter::Hardware
            && options.ResourceBindingTier != D3D12_RESOURCE_BINDING_TIER_3)
    {
        return Err(RhiError::Unavailable(
            "Direct3D 12 requires native shader model 6.6 and ResourceBindingTier 3".into(),
        ));
    }
    Ok(BackendCapabilities {
        adapter,
        feature_level,
        bindless: options.ResourceBindingTier == D3D12_RESOURCE_BINDING_TIER_3,
        compute: true,
        indexed_indirect: true,
        // Recent WARP releases advertise DXR. Never select their software
        // implementation for the simulator's hardware ray-query pass.
        ray_tracing: if adapter == Adapter::Hardware
            && inline
            && options.ResourceBindingTier == D3D12_RESOURCE_BINDING_TIER_3
        {
            RayTracingTier::InlineRayQuery
        } else {
            RayTracingTier::Unsupported
        },
    })
}

/// Queued compaction can outlive the recording call. Always retire command
/// storage before releasing any of the allocations referenced by the list.
struct Submission {
    fence: ID3D12Fence,
    value: u64,
    _allocator: ID3D12CommandAllocator,
    _list: ID3D12GraphicsCommandList,
    _timestamps: Option<Rc<timestamps::Queries>>,
}

impl Drop for Submission {
    fn drop(&mut self) {
        // SAFETY: this fence was signalled on the same queue after this list.
        // A null event waits synchronously. On removal GetCompletedValue returns MAX.
        unsafe {
            if self.fence.GetCompletedValue() >= self.value {
                return;
            }
            let prev = crate::profile::switch(crate::profile::Pass::Wait);
            if self
                .fence
                .SetEventOnCompletion(self.value, Default::default())
                .is_err()
            {
                while self.fence.GetCompletedValue() < self.value {
                    std::thread::yield_now();
                }
            }
            crate::profile::switch(prev);
        }
    }
}

impl Native {
    fn check(self: &Rc<Self>, other: &Rc<Self>) -> Result<()> {
        if Rc::ptr_eq(self, other) {
            Ok(())
        } else {
            Err(RhiError::WrongDevice)
        }
    }

    fn execute(&self, record: impl FnOnce(&ID3D12GraphicsCommandList) -> Result<()>) -> Result<()> {
        self.execute_then(record, || Ok(()))
    }

    fn execute_then(
        &self,
        record: impl FnOnce(&ID3D12GraphicsCommandList) -> Result<()>,
        after_submit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        drop(self.enqueue_then(record, after_submit)?);
        // SAFETY: the synchronous submission has retired or the device was lost.
        unsafe {
            self.device.GetDeviceRemovedReason()?;
        }
        if let Some(validation) = &self.validation {
            validation.check()?;
        }
        Ok(())
    }

    /// The caller retains all referenced resources until dropping the submission.
    fn enqueue(
        &self,
        record: impl FnOnce(&ID3D12GraphicsCommandList) -> Result<()>,
    ) -> Result<Submission> {
        self.enqueue_then(record, || Ok(()))
    }

    fn enqueue_then(
        &self,
        record: impl FnOnce(&ID3D12GraphicsCommandList) -> Result<()>,
        after_submit: impl FnOnce() -> Result<()>,
    ) -> Result<Submission> {
        let value = self
            .serial
            .get()
            .checked_add(1)
            .filter(|v| *v != u64::MAX)
            .ok_or(RhiError::Driver("D3D12 fence exhausted"))?;
        // SAFETY: allocator and list are fresh and use the direct queue's type.
        let (allocator, list) = unsafe {
            let allocator: ID3D12CommandAllocator = self
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                &allocator,
                None,
            )?;
            (allocator, list)
        };
        let queries = self.timestamps.borrow().upgrade();
        let start = queries
            .as_ref()
            .map(|q| q.mark(&list, Some(crate::profile::current())));
        record(&list)?;
        if let (Some(q), Some(start)) = (queries.as_ref(), start) {
            q.resolve(&list, start);
        }
        // SAFETY: only closed lists are submitted. Submission retains the
        // list and allocator while the caller retains recorded resources.
        unsafe {
            list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(list.cast()?)]);
        }
        // Present can enqueue additional work referencing the backbuffer.
        // Signal after it so resize and destruction wait for that work too.
        let result = after_submit();
        self.serial.set(value);
        // SAFETY: this direct queue owns the fence's increasing timeline.
        unsafe {
            self.queue.Signal(&self.fence, value)?;
        }
        let pending = Submission {
            fence: self.fence.clone(),
            value,
            _allocator: allocator,
            _list: list,
            _timestamps: queries,
        };
        // Even a failed Present must retire the preceding draw.
        result?;
        Ok(pending)
    }
}

pub struct Dx12Array(resources::Images);
impl Device for Dx12Device {
    fn compile_material(program: &crate::MaterialProgram) -> Result<()> {
        if program.dxil.get().is_none() {
            let bytes = crate::shader::resolve_dxil(
                crate::shader::ShaderKind::Sampled,
                crate::shader::Stage::Compute,
                Shader::new(&program.wgsl, &program.entry),
            )?;
            let _ = program.dxil.set(bytes);
        }
        Ok(())
    }
    type Uploaded = Dx12Array;
    type Buffer = Dx12Buffer;
    type Texture = Dx12Texture;
    type Pipeline = Dx12Pipeline;
    type Encoder = Dx12Encoder;
    type Queue = Dx12Queue;

    fn adapter_info(&self) -> crate::AdapterInfo {
        self.0.info.clone()
    }
    fn memory_report(&self) -> Option<crate::MemoryReport> {
        let mut report = crate::MemoryReport::from_tally(&self.0.tally);
        if let Some(adapter) = &self.0.adapter {
            crate::dxgi::query_memory(adapter, &mut report);
        }
        Some(report)
    }
    fn pipeline_cache_stats(&self) -> crate::PipelineCacheStats {
        let s = crate::shader::stats_snapshot();
        let mut out = crate::PipelineCacheStats {
            precompiled_shader_hits: s.precompiled_hits,
            disk_shader_hits: s.disk_hits,
            source_shader_compiles: s.source_compiles,
            ..Default::default()
        };
        if let Some(pso) = &self.0.pso {
            let pso = pso.borrow();
            out.pso_hits = pso.hits;
            out.pso_misses = pso.misses;
            out.pso_invalidations = pso.invalidations;
            out.pso_bytes = pso.blob_bytes;
            out.init_ms = pso.init_ms;
        }
        out
    }
    fn flush_pipeline_cache(&self) {
        if let Some(pso) = &self.0.pso {
            pso.borrow_mut().flush();
        }
    }
    fn rebar_stats(&self) -> crate::RebarStats {
        if let Some(ring) = self.0.rebar.borrow().as_ref() {
            ring.stats(self.0.rebar_requested)
        } else {
            crate::RebarStats {
                requested: self.0.rebar_requested,
                ..Default::default()
            }
        }
    }

    fn upload_part(&self, part: crate::ArrayPart<'_, Dx12Array>) -> Result<()> {
        self.0.upload_part(part, &mut self.1.borrow_mut())
    }
    fn stream_arrays(
        &self,
        images: &mut std::collections::VecDeque<crate::TextureArray>,
    ) -> Result<Option<Box<dyn crate::ArrayStream<Self::Uploaded>>>> {
        // Small transfers need neither a second queue nor a worker.
        if images.iter().map(|a| a.rgba.len() as u64).sum::<u64>() < (1 << 20) {
            return Ok(None);
        }
        Ok(Some(Box::new(stream::Loader::start(
            self.0.clone(),
            std::mem::take(images),
        )?)))
    }
    fn uploads_ready(&self) -> Result<bool> {
        self.1.borrow_mut().poll(&self.0)
    }
    fn bind_material(
        &self,
        program: &crate::MaterialProgram,
        images: Vec<Dx12Array>,
    ) -> Result<Dx12Pipeline> {
        program.check(images.len())?;
        for array in &images {
            self.0.check(&array.0.slot.owner)?;
        }
        Self::compile_material(program)?;
        let code = program
            .dxil
            .get()
            .ok_or(RhiError::Driver("missing DXIL material program"))?;
        let mut cache = self.0.material.borrow_mut();
        let mut pipeline = if let Some((_, state)) = cache.as_ref().filter(|(key, _)| key == code) {
            Dx12Pipeline {
                owner: self.0.clone(),
                state: state.clone(),
                kind: PipelineKind::Compute,
                images: None,
            }
        } else {
            let pipeline = self.0.compute_bytecode(code)?;
            *cache = Some((code.clone(), pipeline.state.clone()));
            pipeline
        };
        pipeline.images = Some(images.into_iter().map(|image| image.0).collect());
        Ok(pipeline)
    }

    fn capabilities(&self) -> BackendCapabilities {
        self.0.caps
    }
    fn create_buffer(&self, kind: BufferKind, words: &[u32]) -> Result<Dx12Buffer> {
        if self.3.active.get() && kind == BufferKind::Storage {
            let target = self.0.reserve(kind, validate::buffer(kind, words)?)?;
            self.3
                .inputs
                .borrow_mut()
                .buffer(&self.0, &target, words, 0)?;
            return Ok(target);
        }
        self.0.buffer(kind, words)
    }
    fn create_zeroed_storage(&self, words: u32) -> Result<Dx12Buffer> {
        if words == 0 || words > u32::MAX / 4 {
            return Err(RhiError::Invalid("invalid storage size"));
        }
        self.0.zeroed_storage(words * 4, &self.3)
    }
    fn upload_words(&self, p: crate::BufferPart<'_, Self::Buffer>) -> Result<()> {
        let b = if let Some(b) = p.target.as_ref() {
            b
        } else {
            p.target.insert(self.0.reserve(p.kind, p.bytes)?)
        };
        self.1.borrow_mut().buffer(&self.0, b, p.words, p.at)
    }
    fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Dx12Texture> {
        self.0.texture(width, height, format)
    }
    fn create_render_pipeline(
        &self,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Dx12Pipeline> {
        self.0.graphics(vertex, fragment)
    }
    fn create_compute_pipeline(&self, compute: Shader<'_>) -> Result<Dx12Pipeline> {
        self.0.compute(compute)
    }
    fn create_encoder(&self) -> Dx12Encoder {
        Dx12Encoder::new(self.0.clone())
    }
    fn queue(&self) -> Dx12Queue {
        Dx12Queue(self.0.clone(), self.3.clone())
    }
}

#[test]
fn gpu_clear_covers_the_full_storage_view() -> Result<()> {
    for preference in [AdapterPreference::Warp, AdapterPreference::Auto] {
        let device = Dx12Device::new(preference)?;
        let baseline = device.memory_report().map_or(0, |m| m.tracked_device);
        for count in [1, 257, 262_147] {
            let buffer = device.create_zeroed_storage(count)?;
            assert!(
                device.memory_report().map_or(0, |m| m.tracked_device) > baseline,
                "committed frame storage should be tracked"
            );
            let data = device.queue().read_buffer(&buffer)?;
            assert_eq!(data.len(), count as usize);
            assert!(data.iter().all(|&v| v == 0));
            drop(buffer);
            assert_eq!(
                device.memory_report().map_or(0, |m| m.tracked_device),
                baseline,
                "committed frame storage leaked tracked memory"
            );
        }
        assert!(device.create_zeroed_storage(0).is_err());
        assert!(device.create_zeroed_storage(u32::MAX).is_err());
    }
    Ok(())
}

#[test]
fn wgsl_indices_include_indirect_offsets() -> Result<()> {
    let device = Dx12Device::new(AdapterPreference::Warp)?;
    assert_eq!(
        device.capabilities().ray_tracing,
        RayTracingTier::Unsupported
    );
    let shader = "
    @vertex fn vertex(@builtin(vertex_index) id: u32, @builtin(instance_index) instance: u32)
        -> @builtin(position) vec4f {
        let i = id % 3u;
        return vec4f(select(-1.0, 3.0, i == 1u), select(-1.0, 3.0, i == 2u),
            f32(id / 3u + instance * 4u) / 16., 1.0);
    }
    @fragment fn fragment() -> @location(0) vec4f { return vec4f(1.); }";
    let pipeline = device.create_render_pipeline(
        Shader::new(shader, "vertex"),
        Shader::new(shader, "fragment"),
    )?;
    let indices = device.create_buffer(BufferKind::Index, &[0, 1, 2])?;
    let args = device.create_indirect_batch(&[IndexedIndirect {
        index_count: 3,
        instance_count: 1,
        first_index: 0,
        base_vertex: 3,
        first_instance: 2,
    }])?;
    let color = device.create_texture(1, 1, TextureFormat::Rgba8Unorm)?;
    let depth = device.create_texture(1, 1, TextureFormat::Depth32Float)?;
    let mut encoder = device.create_encoder();
    encoder.draw_indexed_indirect(&pipeline, &color, &depth, &indices, &args)?;
    device.queue().submit(encoder)?;
    assert_eq!(device.queue().read_texture(&color)?, [255; 4]);
    assert_eq!(
        device.queue().read_texture(&depth)?,
        (9.0_f32 / 16.).to_le_bytes()
    );
    Ok(())
}
