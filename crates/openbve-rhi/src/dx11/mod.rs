//! Direct3D 11. A device and its immediate context share one Rc so
//! no context call can race another thread. The public API never exposes COM.
mod commands;
mod pipeline;
mod present;
mod resources;
pub use present::Dx11Swapchain;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_SDK_COMPONENT_MISSING, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice,
};
use windows::core::Interface;

use std::{cell::RefCell, rc::Rc};
use windows::Win32::Graphics::{Direct3D::*, Direct3D11::*};

use crate::{
    Adapter, AdapterPreference, BackendCapabilities, BufferKind, Device, FeatureLevel,
    RayTracingTier, Result, RhiError, Shader, TextureFormat,
};

pub use commands::{Dx11Encoder, Dx11Queue};
pub use pipeline::Dx11Pipeline;
pub use resources::{Dx11Buffer, Dx11Texture};

struct Native {
    settings: crate::GraphicsSettings,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    validation: Option<ID3D11InfoQueue>,
    material: RefCell<Option<(Vec<u8>, ID3D11ComputeShader)>>,
}

pub struct Dx11Device {
    native: Rc<Native>,
    caps: BackendCapabilities,
    info: crate::AdapterInfo,
}

// The portable lighting graph also runs on devices without an RT tier.
impl crate::AccelerationDevice for Dx11Device {
    type Blas = std::convert::Infallible;
    type Tlas = std::convert::Infallible;
    fn build_blas(&self, _: &[[f32; 3]], _: &[u32]) -> Result<Self::Blas> {
        Err(RhiError::UnsupportedRayTracing)
    }
    fn build_streamed_blas(&self, _: &[[f32; 3]], _: &[u32]) -> Result<Self::Blas> {
        Err(RhiError::UnsupportedRayTracing)
    }
    fn build_dynamic_blas(&self, _: &[[f32; 3]], _: &[u32]) -> Result<Self::Blas> {
        Err(RhiError::UnsupportedRayTracing)
    }
    fn update_blas(&self, _: &mut Self::Blas, _: &[[f32; 3]], _: &[u32]) -> Result<()> {
        Err(RhiError::UnsupportedRayTracing)
    }
    fn build_tlas(&self, _: &[crate::Instance<'_, Self::Blas>]) -> Result<Self::Tlas> {
        Err(RhiError::UnsupportedRayTracing)
    }
    fn trace_rays(&self, _: &Self::Tlas, _: &Self::Buffer, _: [u32; 3]) -> Result<()> {
        Err(RhiError::UnsupportedRayTracing)
    }
}

fn output<T>(value: Option<T>) -> Result<T> {
    value.ok_or(RhiError::Driver("missing COM output"))
}

impl Native {
    fn check_validation(&self) -> Result<()> {
        let Some(queue) = &self.validation else {
            return Ok(());
        };
        // SAFETY: GetMessage writes the queried byte length into aligned storage.
        // Consume descriptions while their backing storage and queue are live.
        unsafe {
            for i in 0..queue.GetNumStoredMessagesAllowedByRetrievalFilter() {
                let mut bytes = 0;
                queue.GetMessage(i, None, &mut bytes)?;
                let mut storage = vec![
                    D3D11_MESSAGE::default();
                    bytes.div_ceil(size_of::<D3D11_MESSAGE>()).max(1)
                ];
                queue.GetMessage(i, Some(storage.as_mut_ptr()), &mut bytes)?;
                let message = storage[0];
                if matches!(
                    message.Severity,
                    D3D11_MESSAGE_SEVERITY_ERROR | D3D11_MESSAGE_SEVERITY_CORRUPTION
                ) {
                    if !message.pDescription.is_null() {
                        let text = std::slice::from_raw_parts(
                            message.pDescription,
                            message.DescriptionByteLength,
                        );
                        eprintln!("D3D11 validation failed: {}", String::from_utf8_lossy(text));
                    }
                    return Err(RhiError::Driver("D3D11 debug layer reported an error"));
                }
            }
            queue.ClearStoredMessages();
        }
        Ok(())
    }

    fn check(self: &Rc<Self>, other: &Rc<Self>) -> Result<()> {
        if !Rc::ptr_eq(self, other) {
            return Err(RhiError::WrongDevice);
        }
        Ok(())
    }
}

impl Dx11Device {
    pub fn new(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, false, Default::default())
    }

    pub fn new_with_validation(preference: AdapterPreference) -> Result<Self> {
        Self::new_with_settings(preference, true, Default::default())
    }

    pub fn new_with_settings(
        preference: AdapterPreference,
        debug: bool,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        choose_adapter(preference, |adapter, levels| {
            Self::open(adapter, levels, debug, preference, settings)
        })
    }

    fn open(
        adapter: Adapter,
        levels: &[D3D_FEATURE_LEVEL],
        debug: bool,
        preference: AdapterPreference,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        if adapter == Adapter::Hardware {
            return crate::dxgi::hardware(&crate::dxgi::factory()?, preference, |gpu| {
                Self::create(Some(gpu), levels, debug, settings)
            });
        }
        Self::create(None, levels, debug, settings)
    }

    fn create(
        gpu: Option<&IDXGIAdapter1>,
        levels: &[D3D_FEATURE_LEVEL],
        debug: bool,
        settings: crate::GraphicsSettings,
    ) -> Result<Self> {
        let (driver, adapter) = if gpu.is_some() {
            (D3D_DRIVER_TYPE_UNKNOWN, Adapter::Hardware)
        } else {
            (D3D_DRIVER_TYPE_WARP, Adapter::Warp)
        };
        let (mut device, mut context, mut level) = (None, None, D3D_FEATURE_LEVEL::default());
        let flags = if debug {
            D3D11_CREATE_DEVICE_DEBUG
        } else {
            D3D11_CREATE_DEVICE_FLAG::default()
        };
        // SAFETY: explicit hardware adapter requires UNKNOWN. WARP requires
        // a null adapter. Levels and distinct output slots outlive the call.
        let result = unsafe {
            D3D11CreateDevice(
                gpu.map(|a| a as &IDXGIAdapter),
                driver,
                Default::default(),
                flags,
                Some(levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        if debug
            && result
                .as_ref()
                .is_err_and(|e| e.code() == DXGI_ERROR_SDK_COMPONENT_MISSING)
        {
            return Self::create(gpu, levels, false, settings);
        }
        result?;
        let device = output(device)?;
        let validation = debug.then(|| device.cast()).transpose()?;
        // SAFETY: query the exact adapter used by the newly created device.
        let gpu = unsafe {
            device
                .cast::<IDXGIDevice>()?
                .GetAdapter()?
                .cast::<IDXGIAdapter1>()?
        };
        let feature_level = match level {
            D3D_FEATURE_LEVEL_11_1 => FeatureLevel::Fl11_1,
            D3D_FEATURE_LEVEL_11_0 => FeatureLevel::Fl11_0,
            _ => return Err(RhiError::Driver("unexpected feature level")),
        };
        Ok(Self {
            info: crate::dxgi::info(&gpu, debug)?,
            native: Rc::new(Native {
                settings,
                validation,
                device,
                context: output(context)?,
                material: RefCell::new(None),
            }),
            caps: BackendCapabilities {
                adapter,
                feature_level,
                ray_tracing: RayTracingTier::Unsupported,
                compute: true,
                indexed_indirect: true,
                bindless: false,
            },
        })
    }
}

// Older runtimes fail the entire request when 11_1 appears in the list.
fn choose_adapter<T>(
    preference: AdapterPreference,
    mut open: impl FnMut(Adapter, &[D3D_FEATURE_LEVEL]) -> Result<T>,
) -> Result<T> {
    let mut try_driver = |adapter| {
        open(adapter, &[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0])
            .or_else(|_| open(adapter, &[D3D_FEATURE_LEVEL_11_0]))
    };
    match preference {
        AdapterPreference::Auto => {
            try_driver(Adapter::Hardware).or_else(|_| try_driver(Adapter::Warp))
        }
        AdapterPreference::Hardware | AdapterPreference::HardwareIndex(_) => {
            try_driver(Adapter::Hardware)
        }
        AdapterPreference::Warp | AdapterPreference::Software => try_driver(Adapter::Warp),
    }
}

pub struct Dx11Array(Rc<Native>, ID3D11ShaderResourceView);
impl Device for Dx11Device {
    fn compile_material(program: &crate::MaterialProgram) -> Result<()> {
        if program.sm5.get().is_none() {
            let bytes = crate::shader::resolve_sm5(
                crate::shader::ShaderKind::Sampled,
                crate::shader::Stage::Compute,
                Shader::new(&program.wgsl, &program.entry),
            )?;
            let _ = program.sm5.set(bytes);
        }
        Ok(())
    }
    type Uploaded = Dx11Array;
    type Buffer = Dx11Buffer;
    type Texture = Dx11Texture;
    type Pipeline = Dx11Pipeline;
    type Encoder = Dx11Encoder;
    type Queue = Dx11Queue;

    fn adapter_info(&self) -> crate::AdapterInfo {
        self.info.clone()
    }

    fn upload_part(&self, part: crate::ArrayPart<'_, Dx11Array>) -> Result<()> {
        let target = if let Some(slot) = part.target.as_ref() {
            self.native.check(&slot.0)?;
            slot
        } else {
            part.target.insert(Dx11Array(
                self.native.clone(),
                self.native.allocate_array(part.image)?,
            ))
        };
        // SAFETY: the retained view owns this DEFAULT resource. Every validated
        // box is a full-width span of packed RGBA8 copied before returning.
        unsafe {
            let resource = target.1.GetResource()?;
            for r in &part.regions {
                let rect = D3D11_BOX {
                    left: 0,
                    top: r.y,
                    front: 0,
                    right: r.width,
                    bottom: r.y + r.height,
                    back: 1,
                };
                self.native.context.UpdateSubresource(
                    &resource,
                    r.sub,
                    Some(&rect),
                    part.data[r.offset..].as_ptr().cast(),
                    r.width * 4,
                    0,
                );
            }
        }
        Ok(())
    }
    fn bind_material(
        &self,
        program: &crate::MaterialProgram,
        images: Vec<Dx11Array>,
    ) -> Result<Dx11Pipeline> {
        program.check(images.len())?;
        for array in &images {
            self.native.check(&array.0)?;
        }
        Self::compile_material(program)?;
        let shader = program
            .sm5
            .get()
            .ok_or(RhiError::Driver("missing SM5 material program"))?;
        let views = Some(Rc::new(self.native.upload_images(images)?));
        let mut cache = self.native.material.borrow_mut();
        if let Some((_, cs)) = cache.as_ref().filter(|(key, _)| key == shader) {
            return Ok(Dx11Pipeline {
                owner: self.native.clone(),
                state: pipeline::State::Compute(cs.clone(), views),
            });
        }
        let compiled = self.native.compute_bytecode(shader, views)?;
        if let pipeline::State::Compute(cs, _) = &compiled.state {
            *cache = Some((shader.clone(), cs.clone()));
        }
        Ok(compiled)
    }

    fn capabilities(&self) -> BackendCapabilities {
        self.caps
    }

    fn create_buffer(&self, kind: BufferKind, words: &[u32]) -> Result<Self::Buffer> {
        self.native.buffer(kind, words)
    }
    fn upload_words(&self, p: crate::BufferPart<'_, Self::Buffer>) -> Result<()> {
        let b = if let Some(b) = p.target.as_ref() {
            self.native.check(&b.owner)?;
            b
        } else {
            p.target.insert(self.native.reserve(p.kind, p.bytes, None)?)
        };
        let region = D3D11_BOX {
            left: p.at,
            right: p.at + size_of_val(p.words) as u32,
            bottom: 1,
            back: 1,
            ..Default::default()
        };
        // SAFETY: validated range in the retained DEFAULT buffer, one packed row.
        unsafe {
            self.native.context.UpdateSubresource(
                &b.raw,
                0,
                Some(&region),
                p.words.as_ptr().cast(),
                0,
                0,
            );
        }
        Ok(())
    }
    fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Self::Texture> {
        self.native.texture(width, height, format)
    }
    fn create_render_pipeline(
        &self,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Self::Pipeline> {
        self.native.render_pipeline(vertex, fragment)
    }
    fn create_compute_pipeline(&self, compute: Shader<'_>) -> Result<Self::Pipeline> {
        self.native.compute_pipeline(compute)
    }
    fn create_encoder(&self) -> Self::Encoder {
        Dx11Encoder::new(self.native.clone())
    }
    fn queue(&self) -> Self::Queue {
        Dx11Queue(self.native.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandEncoder, Queue};

    #[test]
    fn warp_at_feature_level_11_0_executes_sm5() -> Result<()> {
        let device = Dx11Device::open(
            Adapter::Warp,
            &[D3D_FEATURE_LEVEL_11_0],
            true,
            AdapterPreference::Warp,
            Default::default(),
        )?;
        assert_eq!(device.capabilities().feature_level, FeatureLevel::Fl11_0);
        let pipeline = device.create_compute_pipeline(Shader::new(
            "@group(0) @binding(0) var<storage, read_write> words: array<u32>;
             @compute @workgroup_size(1) fn cs() { words[0] = 42u; }",
            "cs",
        ))?;
        let buffer = device.create_buffer(BufferKind::Storage, &[0])?;
        let mut encoder = device.create_encoder();
        encoder.dispatch(&pipeline, &buffer, [1; 3])?;
        let queue = device.queue();
        queue.submit(encoder)?;
        assert_eq!(queue.read_buffer(&buffer)?, [42]);
        Ok(())
    }

    #[test]
    fn legacy_runtime_and_unavailable_hardware() -> Result<()> {
        let mut attempts = Vec::new();
        let selected = choose_adapter(AdapterPreference::Auto, |adapter, levels| {
            attempts.push((adapter, levels.to_vec()));
            if adapter == Adapter::Warp && levels == [D3D_FEATURE_LEVEL_11_0] {
                Ok(adapter)
            } else {
                Err(RhiError::Driver("unavailable"))
            }
        })?;
        assert_eq!(selected, Adapter::Warp);
        let both = vec![D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let legacy = vec![D3D_FEATURE_LEVEL_11_0];
        assert_eq!(
            attempts,
            [
                (Adapter::Hardware, both.clone()),
                (Adapter::Hardware, legacy.clone()),
                (Adapter::Warp, both),
                (Adapter::Warp, legacy)
            ]
        );
        Ok(())
    }
}
