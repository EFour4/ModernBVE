//! Vulkan 1.3 ReBAR (`DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`) write-combine ring buffer
//! for linear GPU buffers and ray-tracing build inputs.
//!
//! 2D texture array uploads intentionally bypass this ring and stay on system-memory staging
//! + `vkCmdCopyBufferToImage` to preserve hardware optimal tiling.
use crate::{
    Result,
    hardware::{RebarMode, RebarStats, RebarUploadMode},
    memory::Tally,
};
use ash::vk;
use gpu_allocator::{
    MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator},
};
use std::{cell::RefCell, sync::Arc};

pub(super) struct VulkanRingSlice {
    pub offset: u64,
    pub size: u64,
    pub device_address: u64,
}

pub(super) struct VulkanRebarRing {
    handle: vk::Buffer,
    memory: Option<Allocation>,
    device_address: u64,
    capacity: u64,
    head: u64,
    bytes_uploaded: u64,
    uploads: u64,
    fallbacks: u64,
    tally: Arc<Tally>,
}

impl VulkanRebarRing {
    pub(super) fn try_new(
        device: &ash::Device,
        allocator: &RefCell<Allocator>,
        rebar_memory_types: u32,
        capacity: u64,
        rt_enabled: bool,
        tally: Arc<Tally>,
    ) -> Result<Option<Self>> {
        if capacity == 0 || rebar_memory_types == 0 {
            return Ok(None);
        }
        let mut usage = vk::BufferUsageFlags::TRANSFER_SRC;
        if rt_enabled {
            usage |= vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS
                | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
        }
        let desc = vk::BufferCreateInfo::default().size(capacity).usage(usage);
        // SAFETY: creating a single exclusive linear buffer on a live logical device.
        let handle = match unsafe { device.create_buffer(&desc, None) } {
            Ok(buf) => buf,
            Err(_) => return Ok(None),
        };
        // SAFETY: `handle` belongs to `device`.
        let mut req = unsafe { device.get_buffer_memory_requirements(handle) };
        req.memory_type_bits &= rebar_memory_types;
        if req.memory_type_bits == 0 {
            // SAFETY: destroy unused handle cleanly on fallback.
            unsafe { device.destroy_buffer(handle, None) };
            return Ok(None);
        }
        let alloc = match allocator.borrow_mut().allocate(&AllocationCreateDesc {
            name: "RHI ReBAR ring",
            requirements: req,
            location: MemoryLocation::CpuToGpu,
            linear: true,
            allocation_scheme: AllocationScheme::GpuAllocatorManaged,
        }) {
            Ok(a) => a,
            Err(_) => {
                // SAFETY: destroy unused handle cleanly on fallback.
                unsafe { device.destroy_buffer(handle, None) };
                return Ok(None);
            }
        };
        if alloc.mapped_ptr().is_none() {
            let _ = allocator.borrow_mut().free(alloc);
            // SAFETY: destroy unused handle cleanly on fallback.
            unsafe { device.destroy_buffer(handle, None) };
            return Ok(None);
        }
        // SAFETY: `alloc` satisfies `req` and is uniquely bound to `handle`.
        if unsafe { device.bind_buffer_memory(handle, alloc.memory(), alloc.offset()) }.is_err() {
            let _ = allocator.borrow_mut().free(alloc);
            // SAFETY: destroy unused handle cleanly on fallback.
            unsafe { device.destroy_buffer(handle, None) };
            return Ok(None);
        }
        let device_address = if rt_enabled {
            // SAFETY: `SHADER_DEVICE_ADDRESS` usage was set and device address feature enabled.
            unsafe {
                device.get_buffer_device_address(
                    &vk::BufferDeviceAddressInfo::default().buffer(handle),
                )
            }
        } else {
            0
        };
        let allocated_bytes = alloc.size();
        // ReBAR allocations live in device-local VRAM.
        tally.add(allocated_bytes, false);
        Ok(Some(Self {
            handle,
            memory: Some(alloc),
            device_address,
            capacity,
            head: 0,
            bytes_uploaded: 0,
            uploads: 0,
            fallbacks: 0,
            tally,
        }))
    }

    pub(super) fn handle(&self) -> vk::Buffer {
        self.handle
    }

    /// Write `bytes` sequentially via `copy_nonoverlapping` into the mapped ReBAR slice.
    /// Because Vulkan `Native::execute` is synchronous on the queue, resetting `head` when
    /// wrapping is safe between submissions.
    pub(super) fn write_bytes(&mut self, bytes: &[u8], align: u64) -> Option<VulkanRingSlice> {
        let size = bytes.len() as u64;
        if size == 0 || size > self.capacity {
            self.fallbacks = self.fallbacks.saturating_add(1);
            return None;
        }
        let align = align.max(16);
        let mut offset = self
            .head
            .checked_next_multiple_of(align)
            .unwrap_or(self.capacity);
        if offset
            .checked_add(size)
            .is_none_or(|end| end > self.capacity)
        {
            offset = 0;
        }
        let alloc = self.memory.as_ref()?;
        let base = alloc.mapped_ptr()?.as_ptr().cast::<u8>();
        // SAFETY: `offset + size <= self.capacity <= alloc.size()`, `base` is persistently
        // mapped HOST_VISIBLE | HOST_COHERENT memory, and we write exclusively via
        // `copy_nonoverlapping` without any CPU read from write-combine memory.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(offset as usize), bytes.len());
        }
        self.head = offset + size;
        self.bytes_uploaded = self.bytes_uploaded.saturating_add(size);
        self.uploads = self.uploads.saturating_add(1);
        Some(VulkanRingSlice {
            offset,
            size,
            device_address: self.device_address.saturating_add(offset),
        })
    }

    pub(super) fn write_words(&mut self, words: &[u32], align: u64) -> Option<VulkanRingSlice> {
        let len = size_of_val(words);
        // SAFETY: `&[u32]` is contiguous POD memory valid for `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), len) };
        self.write_bytes(bytes, align)
    }

    pub(super) fn stats(&self, requested: RebarMode) -> RebarStats {
        RebarStats {
            requested,
            mode: RebarUploadMode::VulkanRebar,
            ring_bytes: self.capacity,
            uploaded_bytes: self.bytes_uploaded,
            uploads: self.uploads,
            fallbacks: self.fallbacks,
        }
    }

    pub(super) fn destroy(&mut self, device: &ash::Device, allocator: Option<&RefCell<Allocator>>) {
        if self.handle != vk::Buffer::null() {
            // SAFETY: no pending submissions reference `self.handle`.
            unsafe { device.destroy_buffer(self.handle, None) };
            self.handle = vk::Buffer::null();
        }
        if let Some(alloc) = self.memory.take() {
            let size = alloc.size();
            if let Some(allocator) = allocator {
                let _ = allocator.borrow_mut().free(alloc);
            }
            self.tally.remove(size, false);
        }
    }
}
