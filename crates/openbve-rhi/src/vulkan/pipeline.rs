use super::Native;
use super::sampled::Sampled;
use crate::{Pipeline, PipelineKind, Result, RhiError, Shader, shader::Stage, validate};
use ash::vk;
use std::{ffi::CString, rc::Rc};

#[derive(Clone)]
pub struct VulkanPipeline(pub(super) Rc<PipelineData>);
pub(super) struct PipelineData {
    pub(super) native: Rc<Native>,
    pub(super) handle: vk::Pipeline,
    pub(super) sampled: Option<Sampled>,
    kind: PipelineKind,
}
impl Pipeline for VulkanPipeline {
    fn kind(&self) -> PipelineKind {
        self.0.kind
    }
}
impl Drop for PipelineData {
    fn drop(&mut self) {
        // SAFETY: all commands retaining this pipeline have been retired.
        unsafe { self.native.device.destroy_pipeline(self.handle, None) }
    }
}

struct Module<'a> {
    device: &'a ash::Device,
    handle: vk::ShaderModule,
    entry: CString,
    flags: vk::ShaderStageFlags,
}
impl Module<'_> {
    fn stage(&self) -> vk::PipelineShaderStageCreateInfo<'_> {
        vk::PipelineShaderStageCreateInfo::default()
            .stage(self.flags)
            .module(self.handle)
            .name(&self.entry)
    }
}
impl Drop for Module<'_> {
    fn drop(&mut self) {
        // SAFETY: creation has completed or failed. Pipelines retain no module references.
        unsafe { self.device.destroy_shader_module(self.handle, None) }
    }
}
impl Native {
    fn module(&self, shader: Shader<'_>, stage: Stage) -> Result<Module<'_>> {
        let translation = validate::shader(shader, stage)?;
        self.translated(shader, stage, translation)
    }
    fn translated(
        &self,
        shader: Shader<'_>,
        stage: Stage,
        translation: crate::shader::Translation,
    ) -> Result<Module<'_>> {
        if stage == Stage::Compute {
            let size = translation.workgroup_size;
            let exceeds_axis = size
                .into_iter()
                .zip(self.limits.max_compute_work_group_size)
                .any(|(dim, max)| dim == 0 || dim > max);
            let count = size.into_iter().try_fold(1u32, u32::checked_mul);
            if exceeds_axis
                || count.is_none_or(|n| n > self.limits.max_compute_work_group_invocations)
            {
                return Err(RhiError::Invalid("Vulkan workgroup limit exceeded"));
            }
        }
        let code = translation.spirv;
        let entry =
            CString::new(shader.entry).map_err(|_| RhiError::Invalid("invalid shader entry"))?;
        let flags = match stage {
            Stage::Vertex => vk::ShaderStageFlags::VERTEX,
            Stage::Fragment => vk::ShaderStageFlags::FRAGMENT,
            Stage::Compute => vk::ShaderStageFlags::COMPUTE,
        };
        // SAFETY: validated Naga SPIR-V words remain alive and aligned for creation.
        let handle = unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)
        }?;
        Ok(Module {
            device: &self.device,
            handle,
            entry,
            flags,
        })
    }
    fn finish(
        self: &Rc<Self>,
        kind: PipelineKind,
        sampled: Option<Sampled>,
        creation: std::result::Result<Vec<vk::Pipeline>, (Vec<vk::Pipeline>, vk::Result)>,
    ) -> Result<VulkanPipeline> {
        let handles = creation.map_err(|(partial, error)| {
            for pipeline in partial {
                // SAFETY: every non-null handle returned on failure is owned here.
                unsafe { self.device.destroy_pipeline(pipeline, None) }
            }
            error
        })?;
        let handle = handles
            .into_iter()
            .next()
            .ok_or(RhiError::Driver("missing Vulkan pipeline"))?;
        Ok(VulkanPipeline(Rc::new(PipelineData {
            native: self.clone(),
            handle,
            kind,
            sampled,
        })))
    }
    pub(super) fn compute(self: &Rc<Self>, shader: Shader<'_>) -> Result<VulkanPipeline> {
        let module = self.module(shader, Stage::Compute)?;
        self.compute_pipeline(module, self.layout, None)
    }
    pub(super) fn sampled_pipeline(
        self: &Rc<Self>,
        program: &crate::MaterialProgram,
        images: Vec<super::resources::Image>,
    ) -> Result<VulkanPipeline> {
        let module = self.translated(
            Shader::new("", &program.entry),
            Stage::Compute,
            program.translation.clone(),
        )?;
        let sampled = self.upload(images)?;
        self.compute_pipeline(module, self.sampled_layout, Some(sampled))
    }
    pub(super) fn spirv_pipeline(
        self: &Rc<Self>,
        code: &[u32],
        entry: &std::ffi::CStr,
        layout: vk::PipelineLayout,
    ) -> Result<VulkanPipeline> {
        // SAFETY: validated SPIR-V from the internal Naga compiler.
        let handle = unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(code), None)
        }?;
        let module = Module {
            device: &self.device,
            handle,
            entry: entry.to_owned(),
            flags: vk::ShaderStageFlags::COMPUTE,
        };
        self.compute_pipeline(module, layout, None)
    }
    fn compute_pipeline(
        self: &Rc<Self>,
        module: Module<'_>,
        layout: vk::PipelineLayout,
        sampled: Option<Sampled>,
    ) -> Result<VulkanPipeline> {
        let infos = [vk::ComputePipelineCreateInfo::default()
            .stage(module.stage())
            .layout(layout)];
        // SAFETY: one live shader module and the matching portable layout.
        self.finish(PipelineKind::Compute, sampled, unsafe {
            self.device
                .create_compute_pipelines(vk::PipelineCache::null(), &infos, None)
        })
    }

    pub(super) fn render(
        self: &Rc<Self>,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<VulkanPipeline> {
        let vs = self.module(vertex, Stage::Vertex)?;
        let fs = self.module(fragment, Stage::Fragment)?;
        self.graphics(vs, fs, vk::Format::R8G8B8A8_UNORM, true)
    }
    #[cfg(windows)]
    pub(super) fn presentation_pipeline(
        self: &Rc<Self>,
        format: vk::Format,
        fragment: Shader<'_>,
    ) -> Result<VulkanPipeline> {
        let vs = self.module(
            Shader::new(crate::shader::FULLSCREEN, "fullscreen"),
            Stage::Vertex,
        )?;
        let fs = self.translated(
            fragment,
            Stage::Fragment,
            crate::validate::presentation(fragment)?,
        )?;
        self.graphics(vs, fs, format, false)
    }
    fn graphics(
        self: &Rc<Self>,
        vs: Module<'_>,
        fs: Module<'_>,
        format: vk::Format,
        depth_enabled: bool,
    ) -> Result<VulkanPipeline> {
        let stages = [vs.stage(), fs.stage()];
        let vertex = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_LIST);
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0);
        let samples = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth = vk::PipelineDepthStencilStateCreateInfo::default()
            .depth_test_enable(depth_enabled)
            .depth_write_enable(depth_enabled)
            .depth_compare_op(vk::CompareOp::GREATER_OR_EQUAL);
        let targets = [vk::PipelineColorBlendAttachmentState::default()
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&targets);
        let states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&states);
        let formats = [format];
        let mut rendering = vk::PipelineRenderingCreateInfo::default()
            .color_attachment_formats(&formats)
            .depth_attachment_format(if depth_enabled {
                vk::Format::D32_SFLOAT
            } else {
                vk::Format::UNDEFINED
            });
        let infos = [vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .layout(self.layout)
            .vertex_input_state(&vertex)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&samples)
            .depth_stencil_state(&depth)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .push_next(&mut rendering)];
        // SAFETY: all referenced state lives through the call. The attachment
        // formats match dynamic rendering, and shaders use built-in inputs.
        self.finish(PipelineKind::Render, None, unsafe {
            self.device
                .create_graphics_pipelines(vk::PipelineCache::null(), &infos, None)
        })
    }
}
