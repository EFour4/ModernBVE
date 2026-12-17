//! Build-size query and asynchronous compact copy for streamed geometry.
use super::*;

const COMPACT_SIZE: vk::QueryType = vk::QueryType::ACCELERATION_STRUCTURE_COMPACTED_SIZE_KHR;

pub(super) struct SizeQuery<'a> {
    device: &'a ash::Device,
    pool: vk::QueryPool,
}

impl<'a> SizeQuery<'a> {
    pub(super) fn new(device: &'a ash::Device) -> Result<Self> {
        let info = vk::QueryPoolCreateInfo::default()
            .query_type(COMPACT_SIZE)
            .query_count(1);
        // SAFETY: acceleration structures are enabled and the pool has one result.
        let pool = unsafe { device.create_query_pool(&info, None) }?;
        Ok(Self { device, pool })
    }

    pub(super) fn record(
        &self,
        rt: &RayTracing,
        cmd: vk::CommandBuffer,
        handle: vk::AccelerationStructureKHR,
    ) {
        // SAFETY: the build barrier has published a compactable BLAS and
        // the new query pool is reset before its sole slot is used.
        unsafe {
            self.device.cmd_reset_query_pool(cmd, self.pool, 0, 1);
            rt.api.cmd_write_acceleration_structures_properties(
                cmd,
                &[handle],
                COMPACT_SIZE,
                self.pool,
                0,
            );
        }
    }

    pub(super) fn size(&self) -> Result<u64> {
        let mut result = [0_u64];
        // SAFETY: the build submission completed and there is one u64 result.
        unsafe {
            self.device.get_query_pool_results(
                self.pool,
                0,
                &mut result,
                vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT,
            )
        }?;
        if result[0] == 0 {
            return Err(RhiError::Driver("zero Vulkan compacted BLAS size"));
        }
        Ok(result[0])
    }
}

impl Drop for SizeQuery<'_> {
    fn drop(&mut self) {
        // SAFETY: the build and query submission is synchronous.
        unsafe { self.device.destroy_query_pool(self.pool, None) }
    }
}

/// Owned by the destination structure until its first TLAS build or drop.
pub(super) struct PendingCopy {
    native: Rc<Native>,
    _source: Option<Rc<Structure>>,
    _inputs: Vec<Raw>,
    command: vk::CommandBuffer,
    signal: Option<u64>,
}

impl PendingCopy {
    fn complete(&mut self) -> Result<()> {
        if let Some(signal) = self.signal.take() {
            self.native.wait_for(signal)?;
        }
        Ok(())
    }
}

impl Drop for PendingCopy {
    fn drop(&mut self) {
        let _ = self.complete();
        let native = &self.native;
        // SAFETY: the copy is complete or submission failed. The source
        // retains the command pool and queue through this point.
        unsafe {
            native
                .device
                .free_command_buffers(native.pool, &[self.command])
        }
    }
}

impl Structure {
    pub(super) fn poll(&self) -> Result<bool> {
        let native = &self.storage.native;
        // SAFETY: the retained structure keeps this timeline alive.
        let done = unsafe { native.device.get_semaphore_counter_value(native.timeline) }?;
        if let Some(mut work) = self.pending.take() {
            if work.signal.is_some_and(|signal| signal > done) {
                self.pending.set(Some(work));
                return Ok(false);
            }
            work.signal = None;
        }
        Ok(true)
    }
    pub(super) fn finish_copy(&self) -> Result<()> {
        if let Some(mut copy) = self.pending.take() {
            copy.complete()?;
        }
        Ok(())
    }
}

impl Native {
    pub(super) fn enqueue_geometry(
        self: &Rc<Self>,
        destination: &Structure,
        inputs: Vec<Raw>,
        record: impl FnOnce(&ash::Device, vk::CommandBuffer),
    ) -> Result<()> {
        let allocation = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: this thread owns the queue and the command pool.
        let command = unsafe { self.device.allocate_command_buffers(&allocation) }?
            .into_iter()
            .next()
            .ok_or(RhiError::Driver("missing Vulkan BLAS command buffer"))?;
        let mut pending = PendingCopy {
            native: self.clone(),
            _source: None,
            _inputs: inputs,
            command,
            signal: None,
        };
        // SAFETY: destination and input, index and scratch allocations are retained
        // by the same BLAS until this queue reaches the returned timeline value.
        pending.signal = Some(unsafe { self.submit_commands(command, record) }?);
        destination.pending.set(Some(pending));
        Ok(())
    }
    pub(super) fn compact(
        self: &Rc<Self>,
        source: Rc<Structure>,
        size: u64,
    ) -> Result<Rc<Structure>> {
        let rt = self.rt.as_ref().ok_or(RhiError::UnsupportedRayTracing)?;
        let destination =
            self.allocate_structure(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL, size)?;
        let allocation = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: the pool belongs to the sole queue family and is thread-confined.
        let command = unsafe { self.device.allocate_command_buffers(&allocation) }?
            .into_iter()
            .next()
            .ok_or(RhiError::Driver("missing Vulkan copy command buffer"))?;
        let copy = vk::CopyAccelerationStructureInfoKHR::default()
            .mode(vk::CopyAccelerationStructureModeKHR::COMPACT)
            .src(source.handle)
            .dst(destination.handle);
        let mut pending = PendingCopy {
            native: self.clone(),
            _source: Some(source),
            _inputs: Vec::new(),
            command,
            signal: None,
        };
        // SAFETY: the source was built with ALLOW_COMPACTION. The distinct
        // destination is sized by the driver. Both structures and this fresh
        // command buffer are retained through the timeline signal.
        pending.signal = Some(unsafe {
            self.submit_commands(command, |_, cmd| {
                rt.api.cmd_copy_acceleration_structure(cmd, &copy)
            })
        }?);
        destination.pending.set(Some(pending));
        Ok(destination)
    }
}
