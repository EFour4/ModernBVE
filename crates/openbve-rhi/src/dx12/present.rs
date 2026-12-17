use super::*;
use crate::{
    PresentDevice, WindowHandle, dxgi,
    shader::{self, Stage},
};
use commands::transition;
use windows::Win32::Foundation::RECT;

pub struct Dx12Swapchain {
    in_flight: Option<(Submission, ID3D12Resource, Dx12Buffer)>,
    chain: dxgi::Chain,
    pipeline: Dx12Pipeline,
    targets: ID3D12DescriptorHeap,
    frame: resources::Slot,
    temporal: Option<Rc<temporal::Session>>,
    pending: Option<crate::TemporalFrame>,
}

impl Drop for Dx12Swapchain {
    fn drop(&mut self) {
        self.in_flight.take();
        if let Some(s) = &self.temporal {
            let _ = s.notify(6);
        }
    }
}

impl Dx12Device {
    fn make_chain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
        temporal: Option<Rc<temporal::Session>>,
    ) -> Result<Dx12Swapchain> {
        let vs = pipeline::dxil(shader::translate(
            shader::FULLSCREEN,
            Stage::Vertex,
            "fullscreen",
        )?)?;
        let ps = pipeline::dxil(crate::validate::presentation(fragment)?)?;
        let pipeline = self.0.graphics_state(&vs, &ps, false)?;
        // SAFETY: one CPU-only RTV descriptor. The direct queue completes
        // before this descriptor or the shader-visible frame slot is reused.
        let targets = unsafe {
            self.0
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })?
        };
        Ok(Dx12Swapchain {
            in_flight: None,
            frame: self.0.slot()?,
            chain: if let Some(s) = &temporal {
                dxgi::Chain::create(
                    window,
                    self.0.settings.vsync,
                    s.options.generation != crate::Generation::Fsr3,
                    |factory, hwnd, desc| s.create(&self.0, factory, hwnd, desc),
                )?
            } else {
                dxgi::Chain::new(&self.0.queue.cast()?, window, self.0.settings.vsync)?
            },
            temporal,
            pending: None,
            pipeline,
            targets,
        })
    }
}
impl PresentDevice for Dx12Device {
    type Swapchain = Dx12Swapchain;
    fn vendor_presents(&self) -> u32 {
        self.2.as_ref().map_or(0, |s| s.presents())
    }
    fn begin_simulation(&self) -> Result<()> {
        self.2.as_ref().map_or(Ok(()), |s| s.notify(0))
    }
    fn begin_render(&self) -> Result<()> {
        self.3.active.set(self.2.is_none());
        self.2.as_ref().map_or(Ok(()), |s| s.notify(5))
    }
    fn create_swapchain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
    ) -> Result<Dx12Swapchain> {
        self.make_chain(window, fragment, None)
    }
    fn create_temporal_chain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
        options: crate::TemporalOptions,
    ) -> Result<Dx12Swapchain> {
        let session = self
            .2
            .as_ref()
            .filter(|s| s.options == options)
            .ok_or(RhiError::Invalid("missing temporal session"))?;
        self.make_chain(window, fragment, Some(session.clone()))
    }
    fn reconstruct(
        &self,
        chain: &mut Dx12Swapchain,
        _buffer: &Dx12Buffer,
        frame: &crate::TemporalFrame,
    ) -> Result<()> {
        if chain.temporal.is_none() {
            return Err(RhiError::Invalid(
                "reconstruction requires a temporal swapchain",
            ));
        }
        chain.pending = Some(*frame);
        Ok(())
    }
    fn present(
        &self,
        chain: &mut Self::Swapchain,
        buffer: &Dx12Buffer,
        extent: [u32; 2],
    ) -> Result<()> {
        self.0.check(&chain.pipeline.owner)?;
        self.0.check(&buffer.allocation.owner)?;
        let temporal = chain.temporal.as_deref();
        // Drain before ResizeBuffers or editing the single presentation SRV.
        // The CPU can prepare the next scene while the old frame is running.
        chain.in_flight.take();
        if self.3.active.get() {
            self.3.inputs.borrow_mut().poll(&self.0)?;
        }
        let frame = chain.pending.take();
        if !chain
            .chain
            .begin_with(buffer, extent, || temporal.map_or(Ok(()), |s| s.notify(3)))?
        {
            return Ok(());
        }
        let [width, height] = extent;
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    NumElements: buffer.size_bytes() / 4,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        let source = &**buffer.allocation;
        // SAFETY: DXGI supplies the active buffer index. Descriptors are
        // reserved for this swapchain and the storage range was bounds-checked.
        let (back, rtv) = unsafe {
            let raw = &chain.chain.raw;
            let back: ID3D12Resource = raw.GetBuffer(raw.GetCurrentBackBufferIndex())?;
            let rtv = chain.targets.GetCPUDescriptorHandleForHeapStart();
            self.0.device.CreateRenderTargetView(&back, None, rtv);
            self.0
                .device
                .CreateShaderResourceView(source, Some(&view), chain.frame.cpu());
            (back, rtv)
        };
        let pending = self.0.enqueue_then(
            |list| {
                if let Some(session) = temporal {
                    let f = frame
                        .filter(|f| f.display == extent)
                        .ok_or(RhiError::Invalid("missing reconstruction inputs"))?;
                    session.record(list, buffer, &f)?;
                }
                transition(
                    list,
                    source,
                    D3D12_RESOURCE_STATE_COMMON,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                );
                transition(
                    list,
                    &back,
                    D3D12_RESOURCE_STATE_PRESENT,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                );
                // SAFETY: matching RGBA8 target, and pixel SRV live
                // through the draw. No vertex input or depth attachment is needed.
                unsafe {
                    list.SetDescriptorHeaps(&[Some(self.0.views.clone())]);
                    list.SetGraphicsRootSignature(&self.0.root);
                    list.SetPipelineState(&chain.pipeline.state);
                    list.SetGraphicsRootDescriptorTable(4, chain.frame.gpu());
                    list.OMSetRenderTargets(1, Some(&rtv), false, None);
                    list.RSSetViewports(&[D3D12_VIEWPORT {
                        Width: width as f32,
                        Height: height as f32,
                        MaxDepth: 1.,
                        ..Default::default()
                    }]);
                    list.RSSetScissorRects(&[RECT {
                        right: width as i32,
                        bottom: height as i32,
                        ..Default::default()
                    }]);
                    list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    list.DrawInstanced(3, 1, 0, 0);
                }
                transition(
                    list,
                    &back,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_PRESENT,
                );
                transition(
                    list,
                    source,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    D3D12_RESOURCE_STATE_COMMON,
                );
                Ok(())
            },
            || {
                if let Some(s) = temporal {
                    s.notify(1)?;
                }
                chain.chain.flip()?;
                if let Some(s) = temporal {
                    s.notify(2)?;
                }
                Ok(())
            },
        )?;
        if self.3.active.get() {
            chain.in_flight = Some((pending, back, buffer.clone()));
        } else {
            drop(pending);
            // SAFETY: the submitted draw has completed on this live device.
            unsafe {
                self.0.device.GetDeviceRemovedReason()?;
            }
            if let Some(validation) = &self.0.validation {
                validation.check()?;
            }
        }
        Ok(())
    }
}
