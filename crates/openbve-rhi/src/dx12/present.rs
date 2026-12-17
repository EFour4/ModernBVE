use super::*;
use crate::{
    PresentDevice, WindowHandle, dxgi,
    shader::{self, Stage},
};
use commands::transition;
use windows::Win32::Foundation::RECT;

pub struct Dx12Swapchain {
    chain: dxgi::Chain,
    pipeline: Dx12Pipeline,
    targets: ID3D12DescriptorHeap,
    frame: resources::Slot,
}

impl PresentDevice for Dx12Device {
    type Swapchain = Dx12Swapchain;
    fn create_swapchain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
    ) -> Result<Self::Swapchain> {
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
            frame: self.0.slot()?,
            chain: dxgi::Chain::new(&self.0.queue.cast()?, window)?,
            pipeline,
            targets,
        })
    }

    fn present(
        &self,
        chain: &mut Self::Swapchain,
        buffer: &Dx12Buffer,
        extent: [u32; 2],
    ) -> Result<()> {
        self.0.check(&chain.pipeline.owner)?;
        self.0.check(&buffer.allocation.owner)?;
        if !chain.chain.begin(buffer, extent)? {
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
        self.0.execute_then(
            |list| {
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
            || chain.chain.flip(),
        )
    }
}
