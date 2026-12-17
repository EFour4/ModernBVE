//! Native surface, one acquire semaphore per synchronous queue submission,
//! and one render-complete semaphore per image (the timeline does not retire
//! presentation engine waits).
use super::{Native, VulkanBuffer, VulkanDevice, VulkanPipeline};
use crate::{Buffer, BufferKind, PresentDevice, Result, RhiError, WindowHandle, validate};
use ash::{khr, vk};
use std::rc::Rc;

pub struct VulkanSwapchain {
    native: Rc<Native>,
    physical: vk::PhysicalDevice,
    api: khr::surface::Instance,
    surface: vk::SurfaceKHR,
    images: Option<Images>,
    fragment: crate::Shader<'static>,
    #[cfg(target_os = "macos")]
    _metal_layer: raw_window_metal::Layer,
    _window: WindowHandle,
}

impl Drop for VulkanSwapchain {
    fn drop(&mut self) {
        drop(self.images.take());
        // SAFETY: the window and instance still exist and all swapchains are retired.
        unsafe { self.api.destroy_surface(self.surface, None) }
    }
}

struct Images {
    api: khr::swapchain::Device,
    handle: vk::SwapchainKHR,
    pipeline: VulkanPipeline,
    source: [u32; 2],
    extent: vk::Extent2D,
    acquired: vk::Semaphore,
    targets: Vec<Target>,
}

struct Target {
    image: vk::Image,
    view: vk::ImageView,
    rendered: vk::Semaphore,
}

impl Drop for Images {
    fn drop(&mut self) {
        let native = &self.pipeline.0.native;
        let d = &native.device;
        // SAFETY: queue retirement includes outstanding presentation waits.
        // The swapchain owns the images. Only views and semaphores are ours.
        unsafe {
            let _ = d.queue_wait_idle(native.queue);
            for target in &self.targets {
                d.destroy_image_view(target.view, None);
                d.destroy_semaphore(target.rendered, None);
            }
            d.destroy_semaphore(self.acquired, None);
            self.api.destroy_swapchain(self.handle, None);
        }
    }
}

impl PresentDevice for VulkanDevice {
    type Swapchain = VulkanSwapchain;
    fn create_swapchain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
    ) -> Result<VulkanSwapchain> {
        let (physical, family) = self
            .0
            .presentation
            .ok_or_else(|| RhiError::Unavailable("Vulkan presentation unsupported".into()))?;
        let loader = &self.0._loader;
        let api = khr::surface::Instance::new(&loader._entry, &loader.instance);
        #[cfg(not(target_os = "macos"))]
        let surface = super::wsi::surface(loader, &window)?;
        #[cfg(target_os = "macos")]
        let (surface, layer) = super::macos::surface(loader, &window)?;
        let chain = VulkanSwapchain {
            native: self.0.clone(),
            physical,
            api,
            surface,
            images: None,
            fragment,
            #[cfg(target_os = "macos")]
            _metal_layer: layer,
            _window: window,
        };
        // SAFETY: the queried family and surface belong to this Vulkan instance.
        if !unsafe {
            chain
                .api
                .get_physical_device_surface_support(physical, family, surface)
        }? {
            return Err(RhiError::Unavailable(
                "Vulkan queue cannot present to this window".into(),
            ));
        }
        Ok(chain)
    }

    fn present(
        &self,
        chain: &mut VulkanSwapchain,
        buffer: &VulkanBuffer,
        extent: [u32; 2],
    ) -> Result<()> {
        self.0.check(&chain.native)?;
        self.0.check(&buffer.0.raw.native)?;
        if extent.contains(&0) {
            return Ok(());
        }
        validate::texture(extent[0], extent[1])?;
        if buffer.kind() != BufferKind::Storage {
            return Err(RhiError::Invalid("invalid Vulkan presentation buffer"));
        }
        if chain.images.as_ref().is_none_or(|i| i.source != extent) {
            drop(chain.images.take());
            match chain.create_images(extent) {
                Err(RhiError::Vulkan(vk::Result::ERROR_OUT_OF_DATE_KHR)) => return Ok(()),
                images => chain.images = images?,
            }
        }
        let Some(images) = chain.images.as_ref() else {
            return Ok(());
        };
        // Suboptimal and out-of-date surfaces are rebuilt on the next frame,
        // avoiding a busy loop while the window is being minimized or resized.
        match images.draw(buffer) {
            Ok(false) => Ok(()),
            Ok(true) | Err(RhiError::Vulkan(vk::Result::ERROR_OUT_OF_DATE_KHR)) => {
                drop(chain.images.take());
                Ok(())
            }
            Err(e) => {
                drop(chain.images.take());
                Err(e)
            }
        }
    }
}

fn present_mode(vsync: bool, available: &[vk::PresentModeKHR]) -> vk::PresentModeKHR {
    // Only FIFO is guaranteed. Prefer immediate scanout when explicitly
    // unsynchronised, then mailbox for compositors that reject tearing.
    if !vsync {
        for mode in [vk::PresentModeKHR::IMMEDIATE, vk::PresentModeKHR::MAILBOX] {
            if available.contains(&mode) {
                return mode;
            }
        }
    }
    vk::PresentModeKHR::FIFO
}

#[test]
fn vsync_uses_fifo_and_unlocked_falls_back_to_supported_modes() {
    use vk::PresentModeKHR as Mode;
    let modes = [Mode::FIFO, Mode::MAILBOX, Mode::IMMEDIATE];
    assert_eq!(present_mode(true, &modes), Mode::FIFO);
    assert_eq!(present_mode(false, &modes), Mode::IMMEDIATE);
    assert_eq!(present_mode(false, &modes[..2]), Mode::MAILBOX);
    assert_eq!(present_mode(false, &modes[..1]), Mode::FIFO);
}

fn range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}

impl VulkanSwapchain {
    fn create_images(&self, source: [u32; 2]) -> Result<Option<Images>> {
        let n = &self.native;
        let d = &n.device;
        let api = khr::swapchain::Device::new(&n._loader.instance, d);
        // SAFETY: this presentation-capable surface and physical device are live.
        let (caps, modes, formats) = unsafe {
            (
                self.api
                    .get_physical_device_surface_capabilities(self.physical, self.surface)?,
                self.api
                    .get_physical_device_surface_present_modes(self.physical, self.surface)?,
                self.api
                    .get_physical_device_surface_formats(self.physical, self.surface)?,
            )
        };
        let extent = if caps.current_extent.width == u32::MAX {
            vk::Extent2D {
                width: source[0].clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: source[1].clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        } else {
            caps.current_extent
        };
        if extent.width == 0 || extent.height == 0 {
            return Ok(None);
        }
        let mode = present_mode(n.vsync, &modes);
        let format = formats
            .into_iter()
            .find(|s| {
                s.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
                    && matches!(
                        s.format,
                        vk::Format::B8G8R8A8_UNORM | vk::Format::R8G8B8A8_UNORM
                    )
            })
            .ok_or_else(|| {
                RhiError::Unavailable("no Vulkan SDR UNORM presentation format".into())
            })?;
        let mut count = caps.min_image_count.max(3);
        if caps.max_image_count != 0 {
            count = count.min(caps.max_image_count);
        }
        let alpha = [
            vk::CompositeAlphaFlagsKHR::OPAQUE,
            vk::CompositeAlphaFlagsKHR::INHERIT,
            vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED,
            vk::CompositeAlphaFlagsKHR::POST_MULTIPLIED,
        ]
        .into_iter()
        .find(|&a| caps.supported_composite_alpha.contains(a))
        .ok_or(RhiError::Driver("no supported Vulkan composite alpha mode"))?;
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.surface)
            .min_image_count(count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(alpha)
            .present_mode(mode)
            .clipped(true);
        let pipeline = n.presentation_pipeline(format.format, self.fragment)?;
        // SAFETY: surface format, mode, dimensions and image count were queried above.
        // Images guards all handles on partial initialization failures.
        unsafe {
            let handle = api.create_swapchain(&info, None)?;
            let mut images = Images {
                api,
                handle,
                pipeline,
                source,
                extent,
                acquired: vk::Semaphore::null(),
                targets: Vec::new(),
            };
            images.acquired = d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            for image in images.api.get_swapchain_images(handle)? {
                let view = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(format.format)
                    .subresource_range(range());
                let target = images.targets.push_mut(Target {
                    image,
                    view: d.create_image_view(&view, None)?,
                    rendered: vk::Semaphore::null(),
                });
                target.rendered = d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?;
            }
            Ok(Some(images))
        }
    }
}

impl Images {
    fn draw(&self, buffer: &VulkanBuffer) -> Result<bool> {
        let n = &self.pipeline.0.native;
        // SAFETY: the preceding submit has consumed the acquire semaphore.
        let acquired = unsafe {
            self.api.acquire_next_image(
                self.handle,
                1_000_000_000,
                self.acquired,
                vk::Fence::null(),
            )
        };
        let (index, suboptimal) = match acquired {
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(false),
            result => result?,
        };
        let target = self
            .targets
            .get(index as usize)
            .ok_or(RhiError::Driver("invalid Vulkan swapchain image"))?;
        let sync = Some((self.acquired, target.rendered));
        // SAFETY: only use the acquired image, wait for its acquisition and signal
        // its own present semaphore. The timeline protects the source and command buffer.
        let value = unsafe { n.submit_with_sync(n.cmd, sync, |_, _| self.record(buffer, target)) }?;
        let waits = [target.rendered];
        let chains = [self.handle];
        let indices = [index];
        let info = vk::PresentInfoKHR::default()
            .swapchains(&chains)
            .image_indices(&indices)
            .wait_semaphores(&waits);
        // SAFETY: the submitted transition to PRESENT_SRC_KHR precedes the binary signal.
        let presented = unsafe { self.api.queue_present(n.queue, &info) };
        n.wait_for(value)?;
        Ok(presented? || suboptimal)
    }
    fn record(&self, buffer: &VulkanBuffer, target: &Target) {
        let n = &self.pipeline.0.native;
        let (d, cmd) = (&n.device, n.cmd);
        let stage = vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT;
        let write = vk::AccessFlags2::COLOR_ATTACHMENT_WRITE;
        let layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(target.image)
            .subresource_range(range());
        let begin = [barrier
            .old_layout(vk::ImageLayout::UNDEFINED)
            .new_layout(layout)
            .src_stage_mask(stage)
            .dst_stage_mask(stage)
            .dst_access_mask(write)];
        let end = [barrier
            .old_layout(layout)
            .new_layout(vk::ImageLayout::PRESENT_SRC_KHR)
            .src_stage_mask(stage)
            .src_access_mask(write)];
        // SAFETY: acquire has been waited at color output. The sole queue owns
        // this image for the duration of the render and transition to PRESENT.
        unsafe {
            d.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&begin),
            );
            self.pipeline
                .draw_frame(buffer, self.extent, target.view, layout);
            d.cmd_pipeline_barrier2(
                cmd,
                &vk::DependencyInfo::default().image_memory_barriers(&end),
            );
        }
    }
}

impl VulkanPipeline {
    /// Requires the presentation pipeline, a matching active color target,
    /// and validated pixels on the same active command buffer.
    pub(super) unsafe fn draw_frame(
        &self,
        buffer: &VulkanBuffer,
        extent: vk::Extent2D,
        target: vk::ImageView,
        layout: vk::ImageLayout,
    ) {
        let n = &self.0.native;
        let (d, cmd) = (&n.device, n.cmd);
        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(target)
            .image_layout(layout)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let area = vk::Rect2D::default().extent(extent);
        let view = vk::Viewport::default()
            .width(extent.width as f32)
            .height(extent.height as f32)
            .max_depth(1.0);
        let render = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&color);
        let point = vk::PipelineBindPoint::GRAPHICS;
        // SAFETY: dynamic rendering uses one matching color target and a validated
        // storage set. The shader reads the resolved frame in place.
        unsafe {
            d.cmd_begin_rendering(cmd, &render);
            d.cmd_bind_pipeline(cmd, point, self.0.handle);
            d.cmd_bind_descriptor_sets(cmd, point, n.layout, 0, &[buffer.0.set], &[]);
            d.cmd_set_viewport(cmd, 0, &[view]);
            d.cmd_set_scissor(cmd, 0, &[area]);
            d.cmd_draw(cmd, 3, 1, 0, 0);
            d.cmd_end_rendering(cmd);
        }
    }
}
