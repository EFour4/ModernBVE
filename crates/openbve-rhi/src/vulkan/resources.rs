use super::Native;
use crate::{
    Buffer, BufferKind, IndexedIndirect, Result, RhiError, Texture, TextureFormat, validate,
};
use ash::vk;
use gpu_allocator::{
    MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme},
};
use std::rc::Rc;

const MAX_BUFFERS: u32 = 4096;

impl Native {
    pub(super) fn init_descriptors(&mut self) -> Result<()> {
        // Set zero binds the portable storage argument. Set one is the persistent
        // nonuniformly indexable heap. All updates occur between submissions.
        let capacity = if self.caps.bindless {
            self.limits
                .max_per_stage_descriptor_storage_buffers
                .min(self.limits.max_descriptor_set_storage_buffers)
                .min(self.limits.max_per_stage_resources)
                .saturating_sub(1)
                .min(MAX_BUFFERS)
        } else {
            0
        };
        let mut binding = [vk::DescriptorSetLayoutBinding::default()
            .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE | vk::ShaderStageFlags::FRAGMENT)];
        let mut sizes = vec![
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_BUFFER,
                descriptor_count: capacity + MAX_BUFFERS,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: super::sampled::BUCKETS.len() as u32 * MAX_BUFFERS,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: 4 * MAX_BUFFERS,
            },
        ];
        if self.rt.is_some() {
            sizes.push(vk::DescriptorPoolSize {
                ty: vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
                descriptor_count: MAX_BUFFERS,
            });
        }
        let d = &self.device;
        // SAFETY: descriptor counts are bounded by device limits, the partially
        // bound flag is enabled only on supporting devices, arrays outlive calls.
        unsafe {
            self.descriptors = d.create_descriptor_pool(
                &vk::DescriptorPoolCreateInfo::default()
                    .pool_sizes(&sizes)
                    .max_sets(3 * MAX_BUFFERS + 1)
                    .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET),
                None,
            )?;
            self.single = d.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&binding),
                None,
            )?;
            let mut layouts = vec![self.single];
            binding[0].stage_flags = vk::ShaderStageFlags::COMPUTE;
            if capacity > 0 {
                binding[0].descriptor_count = capacity;
                let flags = [vk::DescriptorBindingFlags::PARTIALLY_BOUND];
                let mut extra =
                    vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&flags);
                self.heap = d.create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default()
                        .bindings(&binding)
                        .push_next(&mut extra),
                    None,
                )?;
                self.table = self.allocate_set(self.heap)?;
                *self.slots.get_mut() = (0..capacity).rev().collect();
                layouts.push(self.heap);
            }
            self.layout = d.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts),
                None,
            )?;
            if self.rt.is_some() {
                let scene = [binding[0]
                    .descriptor_count(1)
                    .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)];
                self.scene = d.create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&scene),
                    None,
                )?;
                let layouts = [self.single, self.scene];
                self.ray_layout = d.create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts),
                    None,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn allocate_set(
        &self,
        layout: vk::DescriptorSetLayout,
    ) -> Result<vk::DescriptorSet> {
        let layouts = [layout];
        let desc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptors)
            .set_layouts(&layouts);
        // SAFETY: pool and layout belong to this single-threaded device.
        unsafe { self.device.allocate_descriptor_sets(&desc) }?
            .into_iter()
            .next()
            .ok_or(RhiError::Driver("missing descriptor set"))
    }

    fn allocate(
        &self,
        requirements: vk::MemoryRequirements,
        location: MemoryLocation,
        linear: bool,
        force_system: bool,
    ) -> Result<(Allocation, u64, bool)> {
        let mut requirements = requirements;
        let use_system = location == MemoryLocation::CpuToGpu
            && self.system_upload_types != 0
            && (force_system
                || self.adapter.hardware.host_visible_device_local_bytes
                    <= crate::HardwareCapabilities::REBAR_MIN_HEAP_BYTES);
        if use_system {
            requirements.memory_type_bits &= self.system_upload_types;
            if requirements.memory_type_bits == 0 {
                return Err(RhiError::Unavailable("no system memory for staging".into()));
            }
        }
        let allocator = self
            .allocator
            .as_ref()
            .ok_or(RhiError::Driver("missing Vulkan allocator"))?;
        let alloc = allocator.borrow_mut().allocate(&AllocationCreateDesc {
            name: if linear { "RHI buffer" } else { "RHI texture" },
            requirements,
            location,
            linear,
            allocation_scheme: AllocationScheme::GpuAllocatorManaged,
        })?;
        let bytes = alloc.size();
        let host = location != MemoryLocation::GpuOnly;
        self.tally.add(bytes, host);
        Ok((alloc, bytes, host))
    }
    fn free(&self, memory: Option<Allocation>, bytes: u64, host: bool) {
        if let (Some(allocator), Some(memory)) = (&self.allocator, memory) {
            let _ = allocator.borrow_mut().free(memory);
            self.tally.remove(bytes, host);
        }
    }

    pub(super) fn raw(
        self: &Rc<Self>,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<Raw> {
        self.raw_with(size, usage, location, false)
    }

    pub(super) fn raw_system_staging(
        self: &Rc<Self>,
        size: u64,
        usage: vk::BufferUsageFlags,
    ) -> Result<Raw> {
        self.raw_with(size, usage, MemoryLocation::CpuToGpu, true)
    }

    fn raw_with(
        self: &Rc<Self>,
        size: u64,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
        force_system: bool,
    ) -> Result<Raw> {
        let desc = vk::BufferCreateInfo::default().size(size).usage(usage);
        // SAFETY: one nonempty, exclusive buffer bound once at the offset
        // returned for its own memory requirements. Raw guards partial failures.
        unsafe {
            let handle = self.device.create_buffer(&desc, None)?;
            let mut raw = Raw {
                native: self.clone(),
                handle,
                memory: None,
                bytes: 0,
                host: location != MemoryLocation::GpuOnly,
                gpu_only: location == MemoryLocation::GpuOnly,
            };
            let requirements = self.device.get_buffer_memory_requirements(handle);
            let (alloc, bytes, host) = self.allocate(requirements, location, true, force_system)?;
            let memory = alloc.memory();
            let offset = alloc.offset();
            raw.memory = Some(alloc);
            raw.bytes = bytes;
            raw.host = host;
            self.device.bind_buffer_memory(handle, memory, offset)?;
            Ok(raw)
        }
    }

    pub(super) fn copy_words_to_gpu(
        self: &Rc<Self>,
        target: &Raw,
        words: &[u32],
        dst_offset: u64,
    ) -> Result<()> {
        if words.is_empty() {
            return Ok(());
        }
        let ring_slice = self
            .rebar
            .borrow_mut()
            .as_mut()
            .and_then(|ring| ring.write_words(words, 16));
        if let Some(slice) = ring_slice {
            let src_handle = self
                .rebar
                .borrow()
                .as_ref()
                .ok_or(RhiError::Driver("missing ReBAR ring"))?
                .handle();
            return self.execute(|d, cmd| {
                // SAFETY: ReBAR ring slice and target buffer stay valid through synchronous submit.
                unsafe {
                    d.cmd_copy_buffer(
                        cmd,
                        src_handle,
                        target.handle,
                        &[vk::BufferCopy {
                            src_offset: slice.offset,
                            dst_offset,
                            size: slice.size,
                        }],
                    );
                }
            });
        }
        let mut stage = self.raw_system_staging(
            size_of_val(words) as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
        )?;
        stage.write_words(words.iter().copied())?;
        self.execute(|d, cmd| {
            // SAFETY: staging buffer and target buffer live through synchronous submit.
            unsafe {
                d.cmd_copy_buffer(
                    cmd,
                    stage.handle,
                    target.handle,
                    &[vk::BufferCopy {
                        src_offset: 0,
                        dst_offset,
                        size: size_of_val(words) as u64,
                    }],
                );
            }
        })
    }

    pub(super) fn buffer(self: &Rc<Self>, kind: BufferKind, words: &[u32]) -> Result<VulkanBuffer> {
        let bytes = validate::buffer(kind, words)?;
        self.reserve(kind, bytes, words)
    }
    pub(super) fn reserve(
        self: &Rc<Self>,
        kind: BufferKind,
        bytes: u32,
        words: &[u32],
    ) -> Result<VulkanBuffer> {
        let mut usage = vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST;
        let mut size = u64::from(bytes);
        match kind {
            BufferKind::Index => usage |= vk::BufferUsageFlags::INDEX_BUFFER,
            BufferKind::Storage | BufferKind::Indirect => {
                if bytes > self.limits.max_storage_buffer_range {
                    return Err(RhiError::Invalid("Vulkan storage range exceeded"));
                }
                usage |=
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDIRECT_BUFFER;
                if kind == BufferKind::Indirect {
                    if bytes / (IndexedIndirect::WORDS as u32 * 4)
                        > self.limits.max_draw_indirect_count
                    {
                        return Err(RhiError::Invalid("Vulkan indirect draw limit exceeded"));
                    }
                    // A private trailing count lets ordinary batches use the same
                    // native counted draw as batches with a GPU-generated count.
                    size += 4;
                }
            }
        }
        let raw = if self.rebar.borrow().is_some() {
            let raw = self.raw(size, usage, MemoryLocation::GpuOnly)?;
            if !words.is_empty() {
                self.copy_words_to_gpu(&raw, words, 0)?;
            }
            if kind == BufferKind::Indirect {
                let n = bytes / (IndexedIndirect::WORDS as u32 * 4);
                self.copy_words_to_gpu(&raw, &[n], u64::from(bytes))?;
            }
            raw
        } else {
            let mut raw = self.raw(size, usage, MemoryLocation::CpuToGpu)?;
            raw.write_words(words.iter().copied())?;
            if kind == BufferKind::Indirect {
                let n = bytes / (IndexedIndirect::WORDS as u32 * 4);
                raw.mapped_mut()?
                    .get_mut(bytes as usize..size as usize)
                    .ok_or(RhiError::Driver("missing indirect count"))?
                    .copy_from_slice(&n.to_le_bytes());
            }
            raw
        };
        let mut data = BufferData {
            raw,
            kind,
            bytes,
            set: vk::DescriptorSet::null(),
            slot: None,
        };
        if kind != BufferKind::Index {
            data.set = self.allocate_set(self.single)?;
            let info = [vk::DescriptorBufferInfo::default()
                .buffer(data.raw.handle)
                .range(bytes.into())];
            let write = vk::WriteDescriptorSet::default()
                .dst_set(data.set)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                .buffer_info(&info);
            let mut writes = vec![write];
            if self.caps.bindless {
                let slot = self
                    .slots
                    .borrow_mut()
                    .pop()
                    .ok_or(RhiError::Invalid("Vulkan descriptor heap full"))?;
                data.slot = Some(slot);
                writes.push(write.dst_set(self.table).dst_array_element(slot));
            }
            // SAFETY: both sets are idle, and only this allocation owns its slot.
            unsafe { self.device.update_descriptor_sets(&writes, &[]) }
        }
        Ok(VulkanBuffer(Rc::new(data)))
    }
}

pub(super) struct Raw {
    pub(super) native: Rc<Native>,
    pub(super) handle: vk::Buffer,
    memory: Option<Allocation>,
    bytes: u64,
    host: bool,
    gpu_only: bool,
}

impl Raw {
    pub(super) fn is_gpu_only(&self) -> bool {
        self.gpu_only
    }
    pub(super) fn mapped_mut(&mut self) -> Result<&mut [u8]> {
        self.memory
            .as_mut()
            .and_then(Allocation::mapped_slice_mut)
            .ok_or(RhiError::Driver("Vulkan upload mapping unavailable"))
    }
    pub(super) fn write_words(&mut self, words: impl Iterator<Item = u32>) -> Result<()> {
        let mut chunks = self.mapped_mut()?.as_chunks_mut::<4>().0.iter_mut();
        for word in words {
            chunks
                .next()
                .ok_or(RhiError::Invalid("Vulkan upload overflow"))?
                .copy_from_slice(&word.to_le_bytes());
        }
        Ok(())
    }
    pub(super) fn read(&self, len: usize) -> Result<&[u8]> {
        // gpu-allocator requires HOST_COHERENT for both mapped locations.
        self.memory
            .as_ref()
            .and_then(Allocation::mapped_slice)
            .and_then(|s| s.get(..len))
            .ok_or(RhiError::Driver("Vulkan readback mapping unavailable"))
    }
}
impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: last owner, no pending submissions, buffer dies before its memory.
        unsafe { self.native.device.destroy_buffer(self.handle, None) };
        self.native.free(self.memory.take(), self.bytes, self.host)
    }
}

pub(super) struct BufferData {
    pub(super) raw: Raw,
    kind: BufferKind,
    bytes: u32,
    pub(super) set: vk::DescriptorSet,
    slot: Option<u32>,
}
impl Drop for BufferData {
    fn drop(&mut self) {
        let native = &self.raw.native;
        if let Some(slot) = self.slot {
            native.slots.borrow_mut().push(slot)
        }
        if self.set != vk::DescriptorSet::null() {
            // SAFETY: submissions have completed and pool allows individual frees.
            unsafe {
                let _ = native
                    .device
                    .free_descriptor_sets(native.descriptors, &[self.set]);
            }
        }
    }
}
#[derive(Clone)]
pub struct VulkanBuffer(pub(super) Rc<BufferData>);
impl VulkanBuffer {
    /// Stable while this resource lives. Index buffers have no storage descriptor.
    pub fn descriptor_index(&self) -> Option<u32> {
        self.0.slot
    }
}
impl Buffer for VulkanBuffer {
    fn kind(&self) -> BufferKind {
        self.0.kind
    }
    fn size_bytes(&self) -> u32 {
        self.0.bytes
    }
}

pub(super) struct Image {
    pub(super) native: Rc<Native>,
    pub(super) handle: vk::Image,
    pub(super) view: vk::ImageView,
    pub(super) aspect: vk::ImageAspectFlags,
    pub(super) extent: vk::Extent3D,
    format: TextureFormat,
    memory: Option<Allocation>,
    bytes: u64,
    host: bool,
}
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: last owner destroys view before image and memory, even on init failure.
        unsafe {
            self.native.device.destroy_image_view(self.view, None);
            self.native.device.destroy_image(self.handle, None);
        }
        self.native.free(self.memory.take(), self.bytes, self.host)
    }
}
#[derive(Clone)]
pub struct VulkanTexture(pub(super) Rc<Image>);
impl Texture for VulkanTexture {
    fn format(&self) -> TextureFormat {
        self.0.format
    }
    fn extent(&self) -> [u32; 2] {
        [self.0.extent.width, self.0.extent.height]
    }
}

impl Native {
    pub(super) fn texture(
        self: &Rc<Self>,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<VulkanTexture> {
        validate::texture(width, height)?;
        if width.max(height) > self.limits.max_image_dimension2_d
            || width > self.limits.max_viewport_dimensions[0]
            || height > self.limits.max_viewport_dimensions[1]
            || width > self.limits.max_framebuffer_width
            || height > self.limits.max_framebuffer_height
        {
            return Err(RhiError::Invalid("Vulkan framebuffer limit exceeded"));
        }
        let (fmt, usage, aspect) = match format {
            TextureFormat::Rgba8Unorm => (
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::COLOR_ATTACHMENT,
                vk::ImageAspectFlags::COLOR,
            ),
            TextureFormat::Depth32Float => (
                vk::Format::D32_SFLOAT,
                vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
                vk::ImageAspectFlags::DEPTH,
            ),
        };
        let extent = vk::Extent3D {
            width,
            height,
            depth: 1,
        };
        let desc = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .extent(extent)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .format(fmt)
            .usage(usage | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST);
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(aspect)
            .level_count(1)
            .layer_count(1);
        let image = self.image(desc, range, vk::ImageViewType::TYPE_2D, format)?;
        let handle = image.handle;
        // SAFETY: transition and clear the new single-subresource image before use.
        unsafe {
            self.execute(|d, cmd| {
                let barriers = [vk::ImageMemoryBarrier2::default()
                    .image(handle)
                    .subresource_range(range)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::GENERAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_stage_mask(vk::PipelineStageFlags2::CLEAR)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)];
                d.cmd_pipeline_barrier2(
                    cmd,
                    &vk::DependencyInfo::default().image_memory_barriers(&barriers),
                );
                if format == TextureFormat::Depth32Float {
                    d.cmd_clear_depth_stencil_image(
                        cmd,
                        handle,
                        vk::ImageLayout::GENERAL,
                        &vk::ClearDepthStencilValue::default(),
                        &[range],
                    )
                } else {
                    d.cmd_clear_color_image(
                        cmd,
                        handle,
                        vk::ImageLayout::GENERAL,
                        &vk::ClearColorValue { uint32: [0; 4] },
                        &[range],
                    )
                }
            })?;
        }
        Ok(VulkanTexture(Rc::new(image)))
    }

    pub(super) fn image(
        self: &Rc<Self>,
        desc: vk::ImageCreateInfo<'_>,
        range: vk::ImageSubresourceRange,
        ty: vk::ImageViewType,
        format: TextureFormat,
    ) -> Result<Image> {
        // SAFETY: matching subresources and format, owned and exclusively
        // bound to the allocator range before any queue access.
        unsafe {
            let handle = self.device.create_image(&desc, None)?;
            let mut image = Image {
                native: self.clone(),
                handle,
                view: vk::ImageView::null(),
                aspect: range.aspect_mask,
                extent: desc.extent,
                format,
                memory: None,
                bytes: 0,
                host: false,
            };
            let requirements = self.device.get_image_memory_requirements(handle);
            let (alloc, bytes, host) =
                self.allocate(requirements, MemoryLocation::GpuOnly, false, false)?;
            let memory = alloc.memory();
            let offset = alloc.offset();
            image.memory = Some(alloc);
            image.bytes = bytes;
            image.host = host;
            self.device.bind_image_memory(handle, memory, offset)?;
            image.view = self.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(handle)
                    .view_type(ty)
                    .format(desc.format)
                    .subresource_range(range),
                None,
            )?;
            Ok(image)
        }
    }
}
