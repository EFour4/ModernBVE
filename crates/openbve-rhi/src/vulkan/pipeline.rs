use super::Native;
use super::sampled::Sampled;
use crate::{
    Pipeline, PipelineKind, Result, RhiError, Shader,
    shader::{self, ShaderKind, Stage},
};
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
    code_hash: [u8; 32],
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
    fn pipeline_cache_handle(&self) -> vk::PipelineCache {
        self.pso
            .as_ref()
            .map_or(vk::PipelineCache::null(), |p| p.borrow().handle)
    }

    fn module(&self, shader: Shader<'_>, stage: Stage) -> Result<Module<'_>> {
        let (words, wg) = shader::resolve_spirv(ShaderKind::Standard, stage, shader)?;
        self.spirv_module(&words, shader.entry, stage, wg)
    }

    fn spirv_module(
        &self,
        code: &[u32],
        entry_name: &str,
        stage: Stage,
        workgroup_size: [u32; 3],
    ) -> Result<Module<'_>> {
        if stage == Stage::Compute {
            let exceeds_axis = workgroup_size
                .into_iter()
                .zip(self.limits.max_compute_work_group_size)
                .any(|(dim, max)| dim == 0 || dim > max);
            let count = workgroup_size.into_iter().try_fold(1u32, u32::checked_mul);
            if exceeds_axis
                || count.is_none_or(|n| n > self.limits.max_compute_work_group_invocations)
            {
                return Err(RhiError::Invalid("Vulkan workgroup limit exceeded"));
            }
        }
        let entry =
            CString::new(entry_name).map_err(|_| RhiError::Invalid("invalid shader entry"))?;
        let flags = match stage {
            Stage::Vertex => vk::ShaderStageFlags::VERTEX,
            Stage::Fragment => vk::ShaderStageFlags::FRAGMENT,
            Stage::Compute => vk::ShaderStageFlags::COMPUTE,
        };
        // SAFETY: `&[u32]` SPIR-V words are contiguous POD bytes for BLAKE3 hashing.
        let code_bytes = unsafe {
            std::slice::from_raw_parts(code.as_ptr().cast::<u8>(), std::mem::size_of_val(code))
        };
        let code_hash = crate::pso::pipeline_hash(&[entry.as_bytes(), code_bytes]);
        // SAFETY: validated Naga/precompiled SPIR-V words remain alive and aligned for creation.
        let handle = unsafe {
            self.device
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(code), None)
        }?;
        Ok(Module {
            device: &self.device,
            handle,
            entry,
            flags,
            code_hash,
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
        let (code, wg) = if let Some((words, wg)) = program.spirv.get() {
            (words.as_slice(), *wg)
        } else {
            let tr = program.ensure_translation()?;
            (tr.spirv.as_slice(), tr.workgroup_size)
        };
        let module = self.spirv_module(code, &program.entry, Stage::Compute, wg)?;
        let sampled = self.upload(images)?;
        self.compute_pipeline(module, self.sampled_layout, Some(sampled))
    }
    pub(super) fn spirv_pipeline(
        self: &Rc<Self>,
        code: &[u32],
        entry: &std::ffi::CStr,
        layout: vk::PipelineLayout,
    ) -> Result<VulkanPipeline> {
        let entry_str = entry
            .to_str()
            .map_err(|_| RhiError::Invalid("invalid shader entry"))?;
        let module = self.spirv_module(code, entry_str, Stage::Compute, [8, 8, 1])?;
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
        let cache = self.pipeline_cache_handle();
        let hash = crate::pso::pipeline_hash(&[
            b"vk_cs",
            &[u8::from(sampled.is_some()), u8::from(self.caps.bindless)],
            &module.code_hash,
        ]);
        // SAFETY: one live shader module, valid pipeline cache (or null), and matching layout.
        let pipeline = self.finish(PipelineKind::Compute, sampled, unsafe {
            self.device.create_compute_pipelines(cache, &infos, None)
        })?;
        if let Some(pso) = &self.pso {
            pso.borrow_mut().record_pipeline(hash);
        }
        Ok(pipeline)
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
    pub(super) fn presentation_pipeline(
        self: &Rc<Self>,
        format: vk::Format,
        fragment: Shader<'_>,
    ) -> Result<VulkanPipeline> {
        let vs = self.module(
            Shader::new(crate::shader::FULLSCREEN, "fullscreen"),
            Stage::Vertex,
        )?;
        let (fs_words, fs_wg) =
            shader::resolve_spirv(ShaderKind::Presentation, Stage::Fragment, fragment)?;
        let fs = self.spirv_module(&fs_words, fragment.entry, Stage::Fragment, fs_wg)?;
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
        let cache = self.pipeline_cache_handle();
        let hash = crate::pso::pipeline_hash(&[
            b"vk_gs",
            &format.as_raw().to_le_bytes(),
            &[u8::from(depth_enabled), u8::from(self.caps.bindless)],
            &vs.code_hash,
            &fs.code_hash,
        ]);
        // SAFETY: all referenced state lives through the call. The attachment
        // formats match dynamic rendering, and shaders use built-in inputs.
        let pipeline = self.finish(PipelineKind::Render, None, unsafe {
            self.device.create_graphics_pipelines(cache, &infos, None)
        })?;
        if let Some(pso) = &self.pso {
            pso.borrow_mut().record_pipeline(hash);
        }
        Ok(pipeline)
    }
}
