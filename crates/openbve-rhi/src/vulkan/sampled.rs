//! Immutable material data in set one. Set zero always belongs to the current frame.
use super::{Native, resources::Image};
use crate::{Result, RhiError, TextureArray, TextureFormat};
use ash::vk;
use std::rc::Rc;

// Bindings 2 through 5 are immutable wrap/clamp sampler permutations.
pub(super) use crate::MATERIAL_REGISTERS as BUCKETS;

pub(super) struct Sampled {
    images: Vec<Image>,
    pub(super) set: vk::DescriptorSet,
}
impl Drop for Sampled {
    fn drop(&mut self) {
        let Some(first) = self.images.first() else {
            return;
        };
        let native = &first.native;
        // SAFETY: the last pipeline owner has retired its commands, and the pool permits frees.
        unsafe {
            let _ = native
                .device
                .free_descriptor_sets(native.descriptors, &[self.set]);
        }
    }
}

pub(super) fn sampler_level(settings: crate::GraphicsSettings, supported: bool, limit: f32) -> f32 {
    if supported {
        f32::from(settings.sampler_level()).min(limit).max(1.)
    } else {
        1.
    }
}

impl Native {
    pub(super) fn init_sampled(&mut self, anisotropy: f32) -> Result<()> {
        let address = |repeat| {
            if repeat {
                vk::SamplerAddressMode::REPEAT
            } else {
                vk::SamplerAddressMode::CLAMP_TO_EDGE
            }
        };
        let base = vk::DescriptorSetLayoutBinding::default()
            .descriptor_count(1)
            .stage_flags(vk::ShaderStageFlags::COMPUTE);
        let mut bindings: Vec<_> = BUCKETS
            .into_iter()
            .map(|binding| {
                base.binding(binding)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            })
            .collect();
        // SAFETY: the requested level was capped at device creation and anisotropy
        // was enabled on this logical device exactly when the level exceeds one.
        // Native owns every initialized handle even if a later creation fails.
        unsafe {
            for (index, sampler) in self.samplers.iter_mut().enumerate() {
                let info = vk::SamplerCreateInfo::default()
                    .min_filter(vk::Filter::LINEAR)
                    .mag_filter(vk::Filter::LINEAR)
                    .mipmap_mode(vk::SamplerMipmapMode::LINEAR)
                    .address_mode_u(address(index & 1 != 0))
                    .address_mode_v(address(index & 2 != 0))
                    .address_mode_w(address(false))
                    .anisotropy_enable(anisotropy > 1.)
                    .max_anisotropy(anisotropy)
                    .max_lod(vk::LOD_CLAMP_NONE);
                *sampler = self.device.create_sampler(&info, None)?;
                bindings.push(
                    base.binding(2 + index as u32)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .immutable_samplers(std::slice::from_ref(sampler)),
                );
            }
            self.sampled = self.device.create_descriptor_set_layout(
                &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                None,
            )?;
            let layouts = [self.single, self.sampled];
            self.sampled_layout = self.device.create_pipeline_layout(
                &vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts),
                None,
            )?;
        }
        Ok(())
    }

    pub(super) fn upload(self: &Rc<Self>, images: Vec<Image>) -> Result<Sampled> {
        let first = images
            .first()
            .ok_or(RhiError::Invalid("missing material texture array"))?;
        let set = self.allocate_set(self.sampled)?;
        let infos = std::array::from_fn::<_, { BUCKETS.len() }, _>(|index| {
            vk::DescriptorImageInfo::default()
                .image_view(images.get(index).unwrap_or(first).view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        });
        let writes: Vec<_> = BUCKETS
            .into_iter()
            .zip(&infos)
            .map(|(binding, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(std::slice::from_ref(info))
            })
            .collect();
        // SAFETY: new idle set, immutable samplers and all views retained by Sampled.
        unsafe { self.device.update_descriptor_sets(&writes, &[]) }
        Ok(Sampled { images, set })
    }

    fn allocate_array(
        self: &Rc<Self>,
        images: &TextureArray,
        range: vk::ImageSubresourceRange,
    ) -> Result<Image> {
        if images.width.max(images.height) > self.limits.max_image_dimension2_d
            || images.layers > self.limits.max_image_array_layers
        {
            return Err(RhiError::Invalid("Vulkan texture array limit exceeded"));
        }
        let desc = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .extent(vk::Extent3D {
                width: images.width,
                height: images.height,
                depth: 1,
            })
            .mip_levels(images.mip_levels)
            .array_layers(images.layers)
            .samples(vk::SampleCountFlags::TYPE_1)
            .format(vk::Format::R8G8B8A8_UNORM)
            .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST);
        self.image(
            desc,
            range,
            vk::ImageViewType::TYPE_2D_ARRAY,
            TextureFormat::Rgba8Unorm,
        )
    }
    pub(super) fn upload_part(
        self: &Rc<Self>,
        part: crate::ArrayPart<'_, super::VulkanArray>,
    ) -> Result<()> {
        let images = part.image;
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(images.layers)
            .level_count(images.mip_levels);
        let first = part.target.is_none();
        let image = if let Some(slot) = part.target.as_ref() {
            self.check(&slot.0.native)?;
            &slot.0
        } else {
            &part
                .target
                .insert(super::VulkanArray(self.allocate_array(images, range)?))
                .0
        };
        // Keep 2D texture array uploads on system-memory linear staging +
        // vkCmdCopyBufferToImage so optimal tiling stays intact and ReBAR stays free.
        let mut source =
            self.raw_system_staging(part.data.len() as u64, vk::BufferUsageFlags::TRANSFER_SRC)?;
        source
            .mapped_mut()?
            .get_mut(..part.data.len())
            .ok_or(RhiError::Driver("short Vulkan staging buffer"))?
            .copy_from_slice(part.data);
        let regions: Vec<_> = part
            .regions
            .iter()
            .map(|r| {
                let sub = vk::ImageSubresourceLayers::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_array_layer(r.sub / images.mip_levels)
                    .layer_count(1)
                    .mip_level(r.sub % images.mip_levels);
                vk::BufferImageCopy::default()
                    .buffer_offset(r.offset as u64)
                    .image_offset(vk::Offset3D {
                        x: 0,
                        y: r.y as i32,
                        z: 0,
                    })
                    .image_extent(vk::Extent3D {
                        width: r.width,
                        height: r.height,
                        depth: 1,
                    })
                    .image_subresource(sub)
            })
            .collect();
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image.handle)
            .subresource_range(range);
        self.execute(|d, cmd| {
            let before = [barrier
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)];
            let after = [barrier
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)];
            // SAFETY: validated packed RGBA8 regions cover each mip/layer exactly once.
            // Both allocations are retained through synchronous execution.
            unsafe {
                if first {
                    d.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&before),
                    );
                }
                d.cmd_copy_buffer_to_image(
                    cmd,
                    source.handle,
                    image.handle,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions,
                );
                if part.last {
                    d.cmd_pipeline_barrier2(
                        cmd,
                        &vk::DependencyInfo::default().image_memory_barriers(&after),
                    );
                }
            }
        })
    }
}
