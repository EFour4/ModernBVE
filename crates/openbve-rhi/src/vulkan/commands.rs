use super::{Native, VulkanBuffer, VulkanDevice, VulkanPipeline, VulkanTexture};
use crate::{
    Buffer, BufferKind, CommandEncoder, CountedEncoder, IndexedIndirect, Queue, Result, RhiError,
    validate,
};
use ash::vk;
use gpu_allocator::MemoryLocation;
use std::rc::Rc;

pub struct VulkanQueue(pub(super) Rc<Native>);
pub struct VulkanEncoder {
    native: Rc<Native>,
    commands: Vec<Command>,
}

enum Command {
    Copy(VulkanBuffer, VulkanBuffer, vk::BufferCopy),
    Dispatch(VulkanPipeline, VulkanBuffer, [u32; 3]),
    Draw {
        pipeline: VulkanPipeline,
        color: VulkanTexture,
        depth: VulkanTexture,
        indices: VulkanBuffer,
        arguments: VulkanBuffer,
        count: Option<VulkanBuffer>,
    },
}

impl VulkanEncoder {
    /// MoltenVK can support multiDrawIndirect without drawIndirectCount.
    /// Mask a private copy on GPU so subsequent commands can reuse the original
    /// arguments. The final count word falls outside the packed draw records.
    fn masked_batch(&mut self, args: &VulkanBuffer, count: &VulkanBuffer) -> Result<VulkanBuffer> {
        let bytes = args.size_bytes();
        let size = bytes
            .checked_add(4)
            .ok_or(RhiError::Invalid("indirect mask overflow"))?;
        let scratch = self.native.reserve(BufferKind::Storage, size, &[])?;
        let mask = self
            .native
            .compute(crate::Shader::new(include_str!("mask.wgsl"), "mask"))?;
        let records = bytes / (IndexedIndirect::WORDS as u32 * 4);
        self.copy_words(args, 0, &scratch, 0, bytes / 4)?;
        self.copy_words(count, 0, &scratch, bytes / 4, 1)?;
        self.dispatch(&mask, &scratch, [records.div_ceil(64).min(65535), 1, 1])?;
        Ok(scratch)
    }

    pub(super) fn new(native: Rc<Native>) -> Self {
        Self {
            native,
            commands: Vec::new(),
        }
    }
    fn draw(
        &mut self,
        pipeline: &VulkanPipeline,
        color: &VulkanTexture,
        depth: &VulkanTexture,
        indices: &VulkanBuffer,
        arguments: &VulkanBuffer,
        count: Option<&VulkanBuffer>,
    ) -> Result<()> {
        for native in [
            &pipeline.0.native,
            &color.0.native,
            &depth.0.native,
            &indices.0.raw.native,
            &arguments.0.raw.native,
        ] {
            self.native.check(native)?;
        }
        validate::draw(pipeline, color, depth, indices, arguments)?;
        if let Some(count) = count {
            self.native.check(&count.0.raw.native)?;
            if count.kind() != BufferKind::Storage {
                return Err(RhiError::Invalid("expected a storage count buffer"));
            }
        }
        let batch = match count {
            Some(counter) if !self.native.counted_draws => self.masked_batch(arguments, counter)?,
            _ => arguments.clone(),
        };
        self.commands.push(Command::Draw {
            pipeline: pipeline.clone(),
            color: color.clone(),
            depth: depth.clone(),
            indices: indices.clone(),
            arguments: batch,
            count: count.cloned(),
        });
        Ok(())
    }
}
impl CommandEncoder<VulkanDevice> for VulkanEncoder {
    fn copy_words(
        &mut self,
        src: &VulkanBuffer,
        from: u32,
        dst: &VulkanBuffer,
        to: u32,
        count: u32,
    ) -> Result<()> {
        self.native.check(&src.0.raw.native)?;
        self.native.check(&dst.0.raw.native)?;
        validate::copy_words(src, from, dst, to, count, Rc::ptr_eq(&src.0, &dst.0))?;
        self.commands.push(Command::Copy(
            src.clone(),
            dst.clone(),
            vk::BufferCopy {
                src_offset: u64::from(from) * 4,
                dst_offset: u64::from(to) * 4,
                size: u64::from(count) * 4,
            },
        ));
        Ok(())
    }
    fn dispatch(
        &mut self,
        pipeline: &VulkanPipeline,
        storage: &VulkanBuffer,
        groups: [u32; 3],
    ) -> Result<()> {
        self.native.check(&pipeline.0.native)?;
        self.native.check(&storage.0.raw.native)?;
        validate::dispatch(pipeline, storage, groups)?;
        self.commands
            .push(Command::Dispatch(pipeline.clone(), storage.clone(), groups));
        Ok(())
    }
    fn draw_indexed_indirect(
        &mut self,
        pipeline: &VulkanPipeline,
        color: &VulkanTexture,
        depth: &VulkanTexture,
        indices: &VulkanBuffer,
        arguments: &VulkanBuffer,
    ) -> Result<()> {
        self.draw(pipeline, color, depth, indices, arguments, None)
    }
}
impl CountedEncoder<VulkanDevice> for VulkanEncoder {
    fn draw_indexed_indirect_count(
        &mut self,
        pipeline: &VulkanPipeline,
        color: &VulkanTexture,
        depth: &VulkanTexture,
        indices: &VulkanBuffer,
        arguments: &VulkanBuffer,
        count: &VulkanBuffer,
    ) -> Result<()> {
        self.draw(pipeline, color, depth, indices, arguments, Some(count))
    }
}

impl Native {
    fn readback_barrier(&self) {
        let barriers = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COPY)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)];
        // SAFETY: after the staging copy, publish transfer writes to the
        // coherent mapping before the host waits for the timeline value.
        unsafe {
            self.device.cmd_pipeline_barrier2(
                self.cmd,
                &vk::DependencyInfo::default().memory_barriers(&barriers),
            )
        }
    }

    /// This baseline queue serializes whole passes, including cross-submission
    /// copies, compute-to-indirect and BLAS-to-TLAS reads.
    pub(super) fn barrier(&self, cmd: vk::CommandBuffer) {
        let barriers = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)];
        // SAFETY: called while recording and outside dynamic rendering scopes.
        unsafe {
            self.device.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().memory_barriers(&barriers),
            )
        }
    }

    pub(super) fn execute(
        &self,
        record: impl FnOnce(&ash::Device, vk::CommandBuffer),
    ) -> Result<()> {
        // SAFETY: execute always waits before the primary command buffer
        // and any captured resources can be reused or freed.
        let next = unsafe { self.submit_commands(self.cmd, record) }?;
        self.wait_for(next)
    }

    /// The command buffer must be idle. Keep it and all recorded resources
    /// alive until wait_for completes for the returned timeline value.
    pub(super) unsafe fn submit_commands(
        &self,
        cmd: vk::CommandBuffer,
        record: impl FnOnce(&ash::Device, vk::CommandBuffer),
    ) -> Result<u64> {
        // SAFETY: inherits the command buffer and resource lifetime contract above.
        unsafe { self.submit_with_sync(cmd, None, record) }
    }

    /// Same contract as submit_commands. The optional acquire/rendered binary
    /// semaphores must outlive their respective waits and signals.
    pub(super) unsafe fn submit_with_sync(
        &self,
        cmd: vk::CommandBuffer,
        sync: Option<(vk::Semaphore, vk::Semaphore)>,
        record: impl FnOnce(&ash::Device, vk::CommandBuffer),
    ) -> Result<u64> {
        let d = &self.device;
        let next = self
            .value
            .get()
            .checked_add(1)
            .ok_or(RhiError::Driver("timeline exhausted"))?;
        // SAFETY: the caller owns this idle primary command buffer. Begin
        // implicitly resets only this buffer, leaving pending copies intact.
        unsafe {
            d.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            self.barrier(cmd);
            record(d, cmd);
            d.end_command_buffer(cmd)?;
            let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(cmd)];
            let mut signals = [
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(self.timeline)
                    .value(next)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
                vk::SemaphoreSubmitInfo::default(),
            ];
            let mut waits = [vk::SemaphoreSubmitInfo::default()];
            let count = if let Some((acquired, rendered)) = sync {
                waits[0] = waits[0]
                    .semaphore(acquired)
                    .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT);
                signals[1] = signals[1]
                    .semaphore(rendered)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS);
                1
            } else {
                0
            };
            let submits = [vk::SubmitInfo2::default()
                .command_buffer_infos(&commands)
                .wait_semaphore_infos(&waits[..count])
                .signal_semaphore_infos(&signals[..=count])];
            d.queue_submit2(self.queue, &submits, vk::Fence::null())?;
            self.value.set(next);
        }
        Ok(next)
    }

    pub(super) fn wait_for(&self, next: u64) -> Result<()> {
        let d = &self.device;
        // SAFETY: the timeline and device outlive this host wait.
        unsafe {
            let semaphores = [self.timeline];
            let values = [next];
            let wait = vk::SemaphoreWaitInfo::default()
                .semaphores(&semaphores)
                .values(&values);
            if let Err(e) = d.wait_semaphores(&wait, u64::MAX) {
                // Even on a host wait failure, retire all references before drop.
                let _ = d.device_wait_idle();
                return Err(e.into());
            }
        }
        if self
            ._loader
            .debug
            .as_ref()
            .is_some_and(super::validation::Debug::failed)
        {
            return Err(RhiError::Driver("Vulkan validation error, see stderr"));
        }
        Ok(())
    }

    fn record(&self, command: &Command) {
        let d = &self.device;
        let cmd = self.cmd;
        // SAFETY: recording on the sole graphics+compute queue family. Every
        // resource was checked at encoding and is retained by command. Image
        // layouts remain GENERAL between renders and readback, and the native
        // max draw count is bounded by the packed argument range.
        unsafe {
            match command {
                Command::Copy(src, dst, region) => d.cmd_copy_buffer(
                    cmd,
                    src.0.raw.handle,
                    dst.0.raw.handle,
                    std::slice::from_ref(region),
                ),
                Command::Dispatch(pipeline, storage, [x, y, z]) => {
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline.0.handle);
                    let (layout, second, n) = if let Some(sampled) = &pipeline.0.sampled {
                        (self.sampled_layout, sampled.set, 2)
                    } else {
                        (
                            self.layout,
                            self.table,
                            if self.caps.bindless { 2 } else { 1 },
                        )
                    };
                    let sets = [storage.0.set, second];
                    d.cmd_bind_descriptor_sets(
                        cmd,
                        vk::PipelineBindPoint::COMPUTE,
                        layout,
                        0,
                        &sets[..n],
                        &[],
                    );
                    d.cmd_dispatch(cmd, *x, *y, *z);
                }
                Command::Draw {
                    pipeline,
                    color,
                    depth,
                    indices,
                    arguments,
                    count,
                } => {
                    let extent = color.0.extent;
                    let area = vk::Rect2D::default().extent(vk::Extent2D {
                        width: extent.width,
                        height: extent.height,
                    });
                    let viewports = [vk::Viewport::default()
                        .width(extent.width as f32)
                        .height(extent.height as f32)
                        .max_depth(1.0)];
                    let attachment = vk::RenderingAttachmentInfo::default()
                        .image_layout(vk::ImageLayout::GENERAL)
                        .load_op(vk::AttachmentLoadOp::CLEAR)
                        .store_op(vk::AttachmentStoreOp::STORE);
                    let colors =
                        [attachment
                            .image_view(color.0.view)
                            .clear_value(vk::ClearValue {
                                color: vk::ClearColorValue { float32: [0.0; 4] },
                            })];
                    let z = attachment
                        .image_view(depth.0.view)
                        .clear_value(vk::ClearValue {
                            depth_stencil: vk::ClearDepthStencilValue::default(),
                        });
                    d.cmd_begin_rendering(
                        cmd,
                        &vk::RenderingInfo::default()
                            .render_area(area)
                            .layer_count(1)
                            .color_attachments(&colors)
                            .depth_attachment(&z),
                    );
                    d.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline.0.handle);
                    d.cmd_set_viewport(cmd, 0, &viewports);
                    d.cmd_set_scissor(cmd, 0, &[area]);
                    d.cmd_bind_index_buffer(cmd, indices.0.raw.handle, 0, vk::IndexType::UINT32);
                    let stride = IndexedIndirect::WORDS as u32 * 4;
                    let bytes = arguments.size_bytes();
                    let args = arguments.0.raw.handle;
                    if !self.counted_draws {
                        d.cmd_draw_indexed_indirect(cmd, args, 0, bytes / stride, stride);
                        d.cmd_end_rendering(cmd);
                        return;
                    }
                    let (counter, offset) = count
                        .as_ref()
                        .map_or((args, u64::from(bytes)), |b| (b.0.raw.handle, 0));
                    d.cmd_draw_indexed_indirect_count(
                        cmd,
                        args,
                        0,
                        counter,
                        offset,
                        bytes / stride,
                        stride,
                    );
                    d.cmd_end_rendering(cmd);
                }
            }
        }
    }
}

impl Queue<VulkanDevice> for VulkanQueue {
    fn submit(&self, encoder: VulkanEncoder) -> Result<()> {
        self.0.check(&encoder.native)?;
        self.0.execute(|_, _| {
            for (i, command) in encoder.commands.iter().enumerate() {
                if i != 0 {
                    self.0.barrier(self.0.cmd)
                }
                self.0.record(command);
            }
        })
    }
    fn read_buffer(&self, buffer: &VulkanBuffer) -> Result<Vec<u32>> {
        self.0.check(&buffer.0.raw.native)?;
        let size = buffer.size_bytes();
        let staging = self.0.raw(
            size.into(),
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        self.0.execute(|d, cmd| {
            // SAFETY: non-overlapping same-sized ranges, both buffers retained.
            unsafe {
                d.cmd_copy_buffer(
                    cmd,
                    buffer.0.raw.handle,
                    staging.handle,
                    &[vk::BufferCopy::default().size(size.into())],
                )
            }
            self.0.readback_barrier();
        })?;
        Ok(staging
            .read(size as usize)?
            .as_chunks()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect())
    }
    fn read_texture(&self, texture: &VulkanTexture) -> Result<Vec<u8>> {
        let image = &texture.0;
        self.0.check(&image.native)?;
        let size = u64::from(image.extent.width) * u64::from(image.extent.height) * 4;
        let staging = self.0.raw(
            size,
            vk::BufferUsageFlags::TRANSFER_DST,
            MemoryLocation::GpuToCpu,
        )?;
        let sub = vk::ImageSubresourceLayers::default()
            .aspect_mask(image.aspect)
            .layer_count(1);
        let region = vk::BufferImageCopy::default()
            .image_extent(image.extent)
            .image_subresource(sub);
        self.0.execute(|d, cmd| {
            // SAFETY: entire initialized, single-sampled GENERAL image. Either
            // format occupies exactly four bytes per texel with tightly packed rows.
            unsafe {
                d.cmd_copy_image_to_buffer(
                    cmd,
                    image.handle,
                    vk::ImageLayout::GENERAL,
                    staging.handle,
                    &[region],
                )
            }
            self.0.readback_barrier();
        })?;
        Ok(staging.read(size as usize)?.to_vec())
    }
}
