use super::*;
use crate::{
    Buffer, PresentDevice, WindowHandle, dxgi,
    shader::{self, Stage},
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

pub struct Dx11Swapchain {
    chain: dxgi::Chain,
    owner: Rc<Native>,
    state: pipeline::RenderState,
}

impl PresentDevice for Dx11Device {
    type Swapchain = Dx11Swapchain;
    fn create_swapchain(
        &self,
        window: WindowHandle,
        fragment: crate::Shader<'static>,
    ) -> Result<Self::Swapchain> {
        let vs = shader::resolve_sm5(
            shader::ShaderKind::Standard,
            Stage::Vertex,
            crate::Shader::new(shader::FULLSCREEN, "fullscreen"),
        )?;
        let ps = shader::resolve_sm5(shader::ShaderKind::Presentation, Stage::Fragment, fragment)?;
        let state = self.native.render_state(&vs, &ps, false)?;
        Ok(Dx11Swapchain {
            chain: dxgi::Chain::new(
                &self.native.device.cast()?,
                window,
                self.native.settings.vsync,
            )?,
            owner: self.native.clone(),
            state,
        })
    }

    fn present(
        &self,
        chain: &mut Self::Swapchain,
        buffer: &Dx11Buffer,
        extent: [u32; 2],
    ) -> Result<()> {
        self.native.check(&chain.owner)?;
        self.native.check(&buffer.owner)?;
        if !chain.chain.begin(buffer, extent)? {
            return Ok(());
        }
        let [width, height] = extent;
        let view = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D_SRV_DIMENSION_BUFFEREX,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                BufferEx: D3D11_BUFFEREX_SRV {
                    NumElements: buffer.size_bytes() / 4,
                    Flags: D3D11_BUFFEREX_SRV_FLAG_RAW.0 as u32,
                    ..Default::default()
                },
            },
        };
        let device = &self.native.device;
        let ctx = &self.native.context;
        let (mut target, mut pixels) = (None, None);
        // SAFETY: D3D11 maps logical buffer 0 to the current backbuffer on
        // each flip. All resources match this device
        // and shader. Detach the SRV and RTV before UAV writes and resize.
        unsafe {
            let back: ID3D11Texture2D = chain.chain.raw.GetBuffer(0)?;
            device.CreateRenderTargetView(&back, None, Some(&mut target))?;
            device.CreateShaderResourceView(&buffer.raw, Some(&view), Some(&mut pixels))?;
            ctx.OMSetRenderTargets(Some(&[target]), None);
            ctx.OMSetDepthStencilState(&chain.state.depth, 0);
            ctx.RSSetState(&chain.state.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]));
            ctx.VSSetShader(&chain.state.vertex, None);
            ctx.PSSetShader(&chain.state.pixel, None);
            ctx.PSSetShaderResources(0, Some(&[pixels]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.Draw(3, 0);
            ctx.ClearState();
            device.GetDeviceRemovedReason()?;
        }
        chain.chain.flip()?;
        self.native.check_validation()
    }
}
