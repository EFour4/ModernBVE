use super::*;
use crate::{
    PresentDevice, WindowHandle, dxgi,
    shader::{self, Stage},
};
use commands::transition;
use windows::Win32::Foundation::RECT;

pub struct Dx12Swapchain {
    in_flight: std::collections::VecDeque<(Submission, ID3D12Resource, Dx12Buffer)>,
    extent: [u32; 2],
    next: usize,
    chain: dxgi::Chain,
    pipeline: Dx12Pipeline,
    targets: ID3D12DescriptorHeap,
    frames: [resources::Slot; 2],
    temporal: Option<Rc<temporal::Session>>,
    pending: Option<crate::TemporalFrame>,
}

impl Drop for Dx12Swapchain {
    fn drop(&mut self) {
        self.in_flight.clear();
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
        let vs = shader::resolve_dxil(
            shader::ShaderKind::Standard,
            Stage::Vertex,
            crate::Shader::new(shader::FULLSCREEN, "fullscreen"),
        )?;
        let ps = shader::resolve_dxil(shader::ShaderKind::Presentation, Stage::Fragment, fragment)?;
        let pipeline = self.0.graphics_state(&vs, &ps, false)?;
        // SAFETY: CPU-only RTV descriptors are consumed at recording time.
        // Shader-visible SRVs have separate, fence-protected frame slots.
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
            in_flight: Default::default(),
            extent: [0; 2],
            next: 0,
            frames: [self.0.slot()?, self.0.slot()?],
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
    fn switch_temporal(&self, next: crate::TemporalOptions) -> Result<()> {
        let mut slot = self.2.borrow_mut();
        if slot.as_ref().is_some_and(|s| Rc::strong_count(s) > 1) {
            return Err(RhiError::Invalid("temporal swapchain still in use"));
        }
        if slot.as_ref().is_some_and(|s| s.options == next) {
            return Ok(());
        }
        let mut parked = self.4.borrow_mut();
        if let Some(old) = slot.take()
            && temporal::Session::nvidia(old.options)
        {
            *parked =
                Some(Rc::try_unwrap(old).map_err(|_| RhiError::Invalid("shared temporal device"))?);
        }
        if next.enabled() {
            *slot = Some(Rc::new(
                if temporal::Session::nvidia(next)
                    && let Some(session) = parked.as_mut()
                {
                    session.configure(next)?;
                    parked
                        .take()
                        .ok_or(RhiError::Invalid("lost temporal context"))?
                } else {
                    temporal::Session::open(next)?
                },
            ));
        }
        Ok(())
    }
    fn profile_frame(&self, frame: u64) -> Result<Option<(u64, crate::profile::Times)>> {
        self.3.clock.borrow_mut().next(&self.0, frame)
    }
    fn vendor_presents(&self) -> u32 {
        self.2.borrow().as_ref().map_or(0, |s| s.presents())
    }
    fn begin_simulation(&self) -> Result<()> {
        self.2.borrow().as_ref().map_or(Ok(()), |s| s.notify(0))
    }
    fn begin_render(&self) -> Result<()> {
        self.3.active.set(true);
        // SAFETY: all queued clears signal this direct-queue timeline.
        let completed = unsafe { self.0.fence.GetCompletedValue() };
        self.3
            .clears
            .borrow_mut()
            .retain(|(s, _, _)| s.value > completed);
        self.2.borrow().as_ref().map_or(Ok(()), |s| s.notify(5))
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
        let session = self.2.borrow();
        let session = session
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
        // Older sidecars have only one internal UAV descriptor. Retire
        // that present before editing it, after submitting the new scene.
        if chain.extent != extent || temporal.is_some_and(|s| !s.double_buffered) {
            chain.in_flight.clear();
            chain.extent = extent;
        } else if chain.in_flight.len() == chain.frames.len() {
            chain.in_flight.pop_front();
        }
        let slot = &chain.frames[chain.next];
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
                .CreateShaderResourceView(source, Some(&view), slot.cpu());
            (back, rtv)
        };
        let pending = self.0.enqueue_then(
            |list| {
                if let Some(session) = temporal {
                    let f = frame
                        .filter(|f| f.display == extent)
                        .ok_or(RhiError::Invalid("missing reconstruction inputs"))?;
                    let previous = crate::profile::switch(crate::profile::Pass::Resolve);
                    let clock = self.0.timestamps.borrow().upgrade();
                    if let Some(q) = &clock {
                        q.mark(list, Some(crate::profile::Pass::Resolve));
                    }
                    let result = session.record(list, buffer, &f);
                    crate::profile::switch(previous);
                    if let Some(q) = clock {
                        q.mark(list, Some(previous));
                    }
                    result?;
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
                    list.SetGraphicsRootDescriptorTable(4, slot.gpu());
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
            chain.in_flight.push_back((pending, back, buffer.clone()));
            chain.next = (chain.next + 1) % chain.frames.len();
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
