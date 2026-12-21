//! Vulkan 1.3 backend. Rc confines the queue, command pool and descriptor
//! updates to one thread. A timeline protects asynchronous BLAS copies.
mod commands;
#[cfg(target_os = "macos")]
mod macos;
mod pipeline;
mod present;
mod pso;
mod rebar;
mod resources;
mod rt;
mod sampled;
#[cfg(test)]
mod tests;
mod validation;
mod wsi;

use crate::{
    Adapter, AdapterInfo, AdapterPreference, BackendCapabilities, BufferKind, Device, FeatureLevel,
    RayTracingTier, Result, RhiError, Shader, TextureFormat,
};
use ash::{khr, vk};
use gpu_allocator::vulkan::{Allocator, AllocatorCreateDesc};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

pub use commands::{VulkanEncoder, VulkanQueue};
pub use pipeline::VulkanPipeline;
pub use present::VulkanSwapchain;
pub use resources::{VulkanBuffer, VulkanTexture};
pub use rt::{VulkanBlas, VulkanTlas};

pub struct VulkanDevice(Rc<Native>, OnceCell<VulkanPipeline>);

fn is_physical(kind: vk::PhysicalDeviceType) -> bool {
    matches!(
        kind,
        vk::PhysicalDeviceType::DISCRETE_GPU | vk::PhysicalDeviceType::INTEGRATED_GPU
    )
}

struct Loader {
    instance: ash::Instance,
    _entry: ash::Entry,
    validation: bool,
    debug: Option<validation::Debug>,
    surfaces: Vec<&'static std::ffi::CStr>,
    #[cfg(windows)]
    win32: Option<khr::win32_surface::Instance>,
}
impl Drop for Loader {
    fn drop(&mut self) {
        drop(self.debug.take());
        // SAFETY: the last Native has destroyed its device, and Entry is still alive.
        unsafe { self.instance.destroy_instance(None) }
    }
}

struct Native {
    vsync: bool,
    _loader: Rc<Loader>,
    device: ash::Device,
    caps: BackendCapabilities,
    counted_draws: bool,
    adapter: AdapterInfo,
    system_upload_types: u32,
    rebar_requested: crate::RebarMode,
    rebar: RefCell<Option<rebar::VulkanRebarRing>>,
    pso: Option<RefCell<pso::VulkanPsoCache>>,
    tally: std::sync::Arc<crate::memory::Tally>,
    local_budget: u64,
    presentation: Option<(vk::PhysicalDevice, u32)>,
    limits: vk::PhysicalDeviceLimits,
    allocator: Option<RefCell<Allocator>>,
    rt: Option<rt::RayTracing>,
    queue: vk::Queue,
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    timeline: vk::Semaphore,
    value: Cell<u64>,
    descriptors: vk::DescriptorPool,
    single: vk::DescriptorSetLayout,
    heap: vk::DescriptorSetLayout,
    table: vk::DescriptorSet,
    slots: RefCell<Vec<u32>>,
    layout: vk::PipelineLayout,
    scene: vk::DescriptorSetLayout,
    ray_layout: vk::PipelineLayout,
    sampled: vk::DescriptorSetLayout,
    sampled_layout: vk::PipelineLayout,
    samplers: [vk::Sampler; 4],
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: fields are null or owned by this device even on partial
        // initialization. No child resources or pending copies remain.
        unsafe {
            let d = &self.device;
            if let Some(pso) = self.pso.take() {
                pso.into_inner().destroy(d);
            }
            if let Some(mut ring) = self.rebar.borrow_mut().take() {
                ring.destroy(d, self.allocator.as_ref());
            }
            d.destroy_command_pool(self.pool, None);
            d.destroy_semaphore(self.timeline, None);
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_pipeline_layout(self.ray_layout, None);
            d.destroy_pipeline_layout(self.sampled_layout, None);
            d.destroy_descriptor_pool(self.descriptors, None);
            d.destroy_descriptor_set_layout(self.sampled, None);
            for sampler in self.samplers {
                d.destroy_sampler(sampler, None);
            }
            d.destroy_descriptor_set_layout(self.scene, None);
            d.destroy_descriptor_set_layout(self.heap, None);
            d.destroy_descriptor_set_layout(self.single, None);
            drop(self.allocator.take());
            d.destroy_device(None);
        }
    }
}

impl VulkanDevice {
    pub fn new(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, false, Default::default())
    }
    pub fn new_with_validation(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, true, Default::default())
    }
    pub fn new_with_settings(
        preference: AdapterPreference,
        request_validation: bool,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        #[cfg(target_os = "macos")]
        let entry = macos::entry()?;
        #[cfg(not(target_os = "macos"))]
        // SAFETY: the system Vulkan loader remains live in Loader until after
        // instance teardown. No user-controlled function pointers are supplied.
        let entry =
            unsafe { ash::Entry::load() }.map_err(|e| RhiError::Unavailable(e.to_string()))?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
        let mut extensions = Vec::new();
        // SAFETY: enumerate names on a live loader, independent of any instance.
        let available = unsafe { entry.enumerate_instance_extension_properties(None) }?;
        let supports = |name| {
            available
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(name))
        };
        let surfaces = wsi::supported(&available);
        if !surfaces.is_empty() {
            extensions.push(khr::surface::NAME.as_ptr());
            extensions.extend(surfaces.iter().map(|name| name.as_ptr()));
        }
        let validation = request_validation && validation::available(&entry)?;
        let debug = validation && supports(ash::ext::debug_utils::NAME);
        if debug {
            extensions.push(ash::ext::debug_utils::NAME.as_ptr());
        }
        let layers = [validation::LAYER.as_ptr()];
        let mut info = vk::InstanceCreateInfo::default().application_info(&app);
        #[cfg(target_os = "macos")]
        if supports(khr::portability_enumeration::NAME) {
            extensions.push(khr::portability_enumeration::NAME.as_ptr());
            info = info.flags(vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR);
        }
        let features = [vk::ValidationFeatureEnableEXT::SYNCHRONIZATION_VALIDATION];
        let mut sync = vk::ValidationFeaturesEXT::default().enabled_validation_features(&features);
        if validation {
            info = info.enabled_layer_names(&layers);
            // SAFETY: only query this layer after verifying it is installed.
            if unsafe { entry.enumerate_instance_extension_properties(Some(validation::LAYER)) }?
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(ash::ext::validation_features::NAME))
            {
                extensions.push(ash::ext::validation_features::NAME.as_ptr());
                info = info.push_next(&mut sync);
            }
        }
        let info = info.enabled_extension_names(&extensions);
        // SAFETY: all requested layer and extension names live through creation.
        let instance = unsafe { entry.create_instance(&info, None) }.map_err(|e| match e {
            vk::Result::ERROR_INCOMPATIBLE_DRIVER | vk::Result::ERROR_INITIALIZATION_FAILED => {
                RhiError::Unavailable(e.to_string())
            }
            _ => e.into(),
        })?;
        let mut loader = Loader {
            #[cfg(windows)]
            win32: (!surfaces.is_empty())
                .then(|| khr::win32_surface::Instance::new(&entry, &instance)),
            surfaces,
            validation,
            debug: None,
            instance,
            _entry: entry,
        };
        if debug {
            loader.debug = Some(validation::Debug::new(&loader)?);
        }
        let loader = Rc::new(loader);
        // SAFETY: all physical handles below are obtained from this live instance.
        let mut adapters = unsafe { loader.instance.enumerate_physical_devices() }?;
        adapters.sort_by_key(|&p| {
            // SAFETY: physical handle belongs to this instance.
            match unsafe { loader.instance.get_physical_device_properties(p) }.device_type {
                vk::PhysicalDeviceType::DISCRETE_GPU => 0,
                vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
                vk::PhysicalDeviceType::CPU => 3,
                _ => 2,
            }
        });
        let mut failure = RhiError::Unavailable("no suitable Vulkan 1.3 adapter".into());
        let mut physical_index = 0;
        for physical in adapters {
            if let AdapterPreference::HardwareIndex(index) = preference {
                if !is_physical(
                    // SAFETY: read-only properties query for this instance's enumerated device.
                    unsafe { loader.instance.get_physical_device_properties(physical) }.device_type,
                ) {
                    continue;
                }
                physical_index += 1;
                if physical_index - 1 != index {
                    continue;
                }
            }
            match Native::open(&loader, physical, preference, settings) {
                Ok(Some(native)) => return Ok(Self(Rc::new(native), OnceCell::new())),
                Ok(None) => {}
                Err(e) => failure = e,
            }
        }
        Err(failure)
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

    fn open(
        loader: &Rc<Loader>,
        physical: vk::PhysicalDevice,
        preference: AdapterPreference,
        settings: crate::GraphicsSettings,
    ) -> Result<Option<Self>> {
        let instance = &loader.instance;
        // SAFETY: physical was enumerated from this instance and is still live.
        let props = unsafe { instance.get_physical_device_properties(physical) };
        let cpu = props.device_type == vk::PhysicalDeviceType::CPU;
        if props.api_version < vk::API_VERSION_1_3
            || !match preference {
                AdapterPreference::Auto => true,
                AdapterPreference::Hardware | AdapterPreference::HardwareIndex(_) => {
                    is_physical(props.device_type)
                }
                AdapterPreference::Software => cpu,
                AdapterPreference::Warp => false,
            }
        {
            return Ok(None);
        }
        // SAFETY: read-only queries for this physical device.
        let (families, extensions) = unsafe {
            (
                instance.get_physical_device_queue_family_properties(physical),
                instance.enumerate_device_extension_properties(physical)?,
            )
        };
        let suitable = |f: &vk::QueueFamilyProperties| {
            f.queue_flags
                .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
        };
        let Some(family) = families.iter().position(suitable) else {
            return Ok(None);
        };
        let family = family as u32;
        let swapchain_available = !loader.surfaces.is_empty()
            && extensions
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(khr::swapchain::NAME));
        #[cfg(windows)]
        let present_family = loader
            .win32
            .as_ref()
            .filter(|_| swapchain_available)
            .and_then(|win32| {
                families.iter().enumerate().find_map(|(i, f)| {
                    // SAFETY: this instance enabled Win32 and the family is enumerated above.
                    (suitable(f)
                        && unsafe {
                            win32.get_physical_device_win32_presentation_support(physical, i as u32)
                        })
                    .then_some(i as u32)
                })
            });
        // The Unix device is created before winit supplies the display.
        // Validate actual surface support when attaching the window.
        #[cfg(not(windows))]
        let present_family = swapchain_available.then_some(family);
        #[cfg(windows)]
        let family = present_family.unwrap_or(family);
        let rt_names = [
            khr::acceleration_structure::NAME,
            khr::deferred_host_operations::NAME,
            khr::ray_query::NAME,
        ];
        let has_rt = rt_names.iter().all(|name| {
            extensions
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(*name))
        });
        let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut accel = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default();
        let mut query = vk::PhysicalDeviceRayQueryFeaturesKHR::default();
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut f12)
            .push_next(&mut f13);
        if has_rt {
            features = features.push_next(&mut accel).push_next(&mut query);
        }
        // SAFETY: output structures form a valid mutable chain and all queried
        // extensions were advertised by the physical device.
        unsafe { instance.get_physical_device_features2(physical, &mut features) };
        let core = features.features;
        if [
            core.robust_buffer_access,
            core.multi_draw_indirect,
            core.draw_indirect_first_instance,
            f12.timeline_semaphore,
            f13.dynamic_rendering,
            f13.synchronization2,
        ]
        .contains(&vk::FALSE)
            || (!cfg!(target_os = "macos") && f12.draw_indirect_count == vk::FALSE)
        {
            return Ok(None);
        }
        let bindless = ![
            core.shader_storage_buffer_array_dynamic_indexing,
            f12.descriptor_indexing,
            f12.runtime_descriptor_array,
            f12.descriptor_binding_partially_bound,
            f12.shader_storage_buffer_array_non_uniform_indexing,
        ]
        .contains(&vk::FALSE)
            && props.limits.max_per_stage_descriptor_storage_buffers >= 4
            && props.limits.max_descriptor_set_storage_buffers >= 4;
        // SAFETY: this read-only format query uses the selected physical device.
        let positions = unsafe {
            instance.get_physical_device_format_properties(physical, vk::Format::R32G32B32_SFLOAT)
        };
        let rt_enabled = is_physical(props.device_type)
            && crate::hardware::can_trace(
                &props
                    .device_name_as_c_str()
                    .map_or_else(|_| Default::default(), |s| s.to_string_lossy()),
            )
            && has_rt
            && positions
                .buffer_features
                .contains(vk::FormatFeatureFlags::ACCELERATION_STRUCTURE_VERTEX_BUFFER_KHR)
            && ![
                f12.buffer_device_address,
                accel.acceleration_structure,
                query.ray_query,
            ]
            .contains(&vk::FALSE);
        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&priorities)];
        let anisotropy = sampled::sampler_level(
            settings,
            core.sampler_anisotropy == vk::TRUE,
            props.limits.max_sampler_anisotropy,
        );
        let core = vk::PhysicalDeviceFeatures::default()
            .shader_storage_buffer_array_dynamic_indexing(bindless)
            .robust_buffer_access(true)
            .sampler_anisotropy(anisotropy > 1.)
            .multi_draw_indirect(true)
            .draw_indirect_first_instance(true);
        let counted_draws = f12.draw_indirect_count == vk::TRUE;
        let mut f12 = vk::PhysicalDeviceVulkan12Features::default()
            .draw_indirect_count(counted_draws)
            .timeline_semaphore(true)
            .buffer_device_address(rt_enabled)
            .descriptor_indexing(bindless)
            .runtime_descriptor_array(bindless)
            .descriptor_binding_partially_bound(bindless)
            .shader_storage_buffer_array_non_uniform_indexing(bindless);
        let mut f13 = vk::PhysicalDeviceVulkan13Features::default()
            .dynamic_rendering(true)
            .synchronization2(true);
        let mut names = Vec::new();
        if present_family.is_some() {
            names.push(khr::swapchain::NAME.as_ptr());
        }
        #[cfg(target_os = "macos")]
        if extensions
            .iter()
            .any(|e| e.extension_name_as_c_str() == Ok(khr::portability_subset::NAME))
        {
            names.push(khr::portability_subset::NAME.as_ptr());
        }
        let mut desc = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_features(&core)
            .push_next(&mut f12)
            .push_next(&mut f13);
        let mut enabled = vk::PhysicalDeviceAccelerationStructureFeaturesKHR::default()
            .acceleration_structure(true);
        let mut rq = vk::PhysicalDeviceRayQueryFeaturesKHR::default().ray_query(true);
        if rt_enabled {
            names.extend(rt_names.map(|n| n.as_ptr()));
            desc = desc.push_next(&mut enabled).push_next(&mut rq);
        }
        let desc = desc.enabled_extension_names(&names);
        // SAFETY: supported features and queue were queried above. pNext lives through creation.
        let device = unsafe { instance.create_device(physical, &desc, None) }?;
        let mut native = Self::init(
            loader, physical, props, family, device, bindless, rt_enabled,
        )?;
        if extensions
            .iter()
            .any(|e| e.extension_name_as_c_str() == Ok(ash::ext::memory_budget::NAME))
        {
            let mut budgets = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
            let mut p = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budgets);
            // SAFETY: extension is advertised and the output chain lives through the call.
            unsafe {
                instance.get_physical_device_memory_properties2(physical, &mut p);
            }
            let memory = p.memory_properties;
            let budget: u64 = memory
                .memory_heaps_as_slice()
                .iter()
                .zip(budgets.heap_budget)
                .filter(|(h, _)| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
                .map(|(_, b)| b)
                .sum();
            if budget > 0 {
                native.adapter.hardware.local_budget =
                    native.adapter.hardware.local_budget.min(budget);
            }
        }
        native.presentation = present_family.map(|f| (physical, f));
        native.counted_draws = counted_draws;
        native.vsync = settings.vsync;
        native.init_sampled(anisotropy)?;
        Ok(Some(native))
    }

    fn init(
        loader: &Rc<Loader>,
        physical: vk::PhysicalDevice,
        props: vk::PhysicalDeviceProperties,
        family: u32,
        device: ash::Device,
        bindless: bool,
        rt_enabled: bool,
    ) -> Result<Self> {
        // SAFETY: one queue was requested for this family.
        let queue = unsafe { device.get_device_queue(family, 0) };
        let rt = rt_enabled.then(|| rt::RayTracing::new(&loader.instance, physical, &device));
        let caps = BackendCapabilities {
            adapter: if is_physical(props.device_type) {
                Adapter::Hardware
            } else {
                Adapter::Software
            },
            feature_level: FeatureLevel::Vulkan13,
            ray_tracing: if rt_enabled {
                RayTracingTier::InlineRayQuery
            } else {
                RayTracingTier::Unsupported
            },
            compute: true,
            indexed_indirect: true,
            bindless,
        };
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut subgroup = vk::PhysicalDeviceSubgroupSizeControlProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default()
            .push_next(&mut driver)
            .push_next(&mut subgroup);
        // SAFETY: Vulkan 1.3 includes driver properties in the core API.
        unsafe {
            loader
                .instance
                .get_physical_device_properties2(physical, &mut properties)
        }
        // SAFETY: physical belongs to the live instance. Count each heap once,
        // including host-visible BAR memory only if it is device-local.
        let memory = unsafe {
            loader
                .instance
                .get_physical_device_memory_properties(physical)
        };
        let vram_bytes = memory
            .memory_heaps_as_slice()
            .iter()
            .filter(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .map(|heap| heap.size)
            .sum();
        let name = props
            .device_name_as_c_str()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|_| format!("device {:x}", props.device_id));
        let mut hardware =
            crate::HardwareCapabilities::probe(props.vendor_id, &name, vram_bytes, vram_bytes);
        hardware.device_id = props.device_id;
        hardware.wave = [subgroup.min_subgroup_size, subgroup.max_subgroup_size];
        hardware.bindless = bindless;
        hardware.hardware_rt = rt_enabled;
        let mut system_upload_types = 0;
        let mut rebar_upload_types = 0;
        for (index, t) in memory.memory_types_as_slice().iter().enumerate() {
            if t.property_flags
                .contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
            {
                let heap = memory.memory_heaps[t.heap_index as usize];
                if heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) {
                    if t.property_flags.contains(
                        vk::MemoryPropertyFlags::DEVICE_LOCAL
                            | vk::MemoryPropertyFlags::HOST_VISIBLE
                            | vk::MemoryPropertyFlags::HOST_COHERENT,
                    ) {
                        hardware.host_visible_device_local_bytes =
                            hardware.host_visible_device_local_bytes.max(heap.size);
                        if heap.size > crate::HardwareCapabilities::REBAR_MIN_HEAP_BYTES {
                            rebar_upload_types |= 1 << index;
                        }
                    }
                } else if t
                    .property_flags
                    .contains(vk::MemoryPropertyFlags::HOST_COHERENT)
                {
                    system_upload_types |= 1 << index;
                }
            }
        }
        let rebar_requested = crate::cache::config().rebar;
        let (rebar_mode, rebar_ring_bytes) =
            hardware.resolve_rebar(FeatureLevel::Vulkan13, rebar_requested, false);
        let tally = std::sync::Arc::new(crate::memory::Tally::default());
        let local_budget = hardware.local_budget;
        let mut native = Self {
            system_upload_types,
            rebar_requested,
            rebar: RefCell::new(None),
            pso: None,
            tally: tally.clone(),
            local_budget,
            _loader: loader.clone(),
            counted_draws: false,
            adapter: AdapterInfo {
                vram_bytes,
                name,
                hardware,
                driver: driver
                    .driver_info_as_c_str()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map_or_else(
                        || format!("{:#010x}", props.driver_version),
                        |s| s.to_string_lossy().into_owned(),
                    ),
                validation: loader.validation,
            },
            vsync: false,
            presentation: None,
            device,
            caps,
            limits: props.limits,
            allocator: None,
            rt,
            queue,
            pool: vk::CommandPool::null(),
            cmd: vk::CommandBuffer::null(),
            timeline: vk::Semaphore::null(),
            value: Cell::new(0),
            descriptors: vk::DescriptorPool::null(),
            single: vk::DescriptorSetLayout::null(),
            heap: vk::DescriptorSetLayout::null(),
            table: vk::DescriptorSet::null(),
            slots: RefCell::default(),
            layout: vk::PipelineLayout::null(),
            scene: vk::DescriptorSetLayout::null(),
            ray_layout: vk::PipelineLayout::null(),
            sampled: vk::DescriptorSetLayout::null(),
            sampled_layout: vk::PipelineLayout::null(),
            samplers: [vk::Sampler::null(); 4],
        };
        let d = &native.device;
        native.allocator = Some(RefCell::new(Allocator::new(&AllocatorCreateDesc {
            instance: loader.instance.clone(),
            device: d.clone(),
            physical_device: physical,
            buffer_device_address: rt_enabled,
            debug_settings: Default::default(),
            allocation_sizes: Default::default(),
        })?));
        if rebar_mode == crate::RebarUploadMode::VulkanRebar
            && rebar_upload_types != 0
            && let Some(alloc) = native.allocator.as_ref()
            && let Some(ring) = rebar::VulkanRebarRing::try_new(
                d,
                alloc,
                rebar_upload_types,
                rebar_ring_bytes,
                rt_enabled,
                tally,
            )?
        {
            native.adapter.hardware.rebar_ring_bytes = rebar_ring_bytes;
            native.rebar = RefCell::new(Some(ring));
        }
        native.pso = Some(RefCell::new(pso::VulkanPsoCache::open(
            d,
            &props,
            &native.adapter.driver,
        )));
        // SAFETY: one primary command buffer from the chosen queue family.
        // Timeline support was checked and enabled during device creation.
        unsafe {
            native.pool = d.create_command_pool(
                &vk::CommandPoolCreateInfo::default()
                    .queue_family_index(family)
                    .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?;
            native.cmd = d
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(native.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )?
                .into_iter()
                .next()
                .ok_or(RhiError::Driver("missing Vulkan command buffer"))?;
            let mut timeline =
                vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE);
            native.timeline = d.create_semaphore(
                &vk::SemaphoreCreateInfo::default().push_next(&mut timeline),
                None,
            )?;
        }
        native.init_descriptors()?;
        Ok(native)
    }
}

pub struct VulkanArray(resources::Image);
impl Device for VulkanDevice {
    type Uploaded = VulkanArray;
    type Buffer = VulkanBuffer;
    type Texture = VulkanTexture;
    type Pipeline = VulkanPipeline;
    type Encoder = VulkanEncoder;
    type Queue = VulkanQueue;
    fn capabilities(&self) -> BackendCapabilities {
        self.0.caps
    }
    fn adapter_info(&self) -> AdapterInfo {
        self.0.adapter.clone()
    }
    fn memory_report(&self) -> Option<crate::MemoryReport> {
        let mut report = crate::MemoryReport::from_tally(&self.0.tally);
        report.local_budget = self.0.local_budget;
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
            pso.borrow_mut().flush(&self.0.device);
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
    fn upload_part(&self, part: crate::ArrayPart<'_, VulkanArray>) -> Result<()> {
        self.0.upload_part(part)
    }
    fn bind_material(
        &self,
        program: &crate::MaterialProgram,
        arrays: Vec<VulkanArray>,
    ) -> Result<Self::Pipeline> {
        program.check(arrays.len())?;
        for array in &arrays {
            self.0.check(&array.0.native)?;
        }
        self.0
            .sampled_pipeline(program, arrays.into_iter().map(|item| item.0).collect())
    }
    fn create_buffer(&self, kind: BufferKind, words: &[u32]) -> Result<Self::Buffer> {
        self.0.buffer(kind, words)
    }
    fn upload_words(&self, p: crate::BufferPart<'_, Self::Buffer>) -> Result<()> {
        let Some(b) = p.target.as_mut() else {
            *p.target = Some(self.0.reserve(p.kind, p.bytes, p.words)?);
            return Ok(());
        };
        if b.0.raw.is_gpu_only() {
            return self.0.copy_words_to_gpu(&b.0.raw, p.words, u64::from(p.at));
        }
        let raw = &mut Rc::get_mut(&mut b.0)
            .ok_or(RhiError::Invalid("shared upload buffer"))?
            .raw;
        self.0.check(&raw.native)?;
        let start = p.at as usize;
        let dst = raw
            .mapped_mut()?
            .get_mut(start..start + size_of_val(p.words))
            .ok_or(RhiError::Invalid("short transfer"))?;
        // SAFETY: a u32 slice contains no padding, and the read-only byte
        // view remains valid for this copy into a disjoint private allocation.
        let src = unsafe { std::slice::from_raw_parts(p.words.as_ptr().cast(), dst.len()) };
        dst.copy_from_slice(src);
        Ok(())
    }
    fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Self::Texture> {
        self.0.texture(width, height, format)
    }
    fn create_render_pipeline(
        &self,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Self::Pipeline> {
        self.0.render(vertex, fragment)
    }
    fn create_compute_pipeline(&self, shader: Shader<'_>) -> Result<Self::Pipeline> {
        self.0.compute(shader)
    }
    fn create_encoder(&self) -> Self::Encoder {
        VulkanEncoder::new(self.0.clone())
    }
    fn queue(&self) -> Self::Queue {
        VulkanQueue(self.0.clone())
    }
}
