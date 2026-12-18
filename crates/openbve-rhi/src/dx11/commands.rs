use std::rc::Rc;

use windows::{
    Win32::Graphics::{
        Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Direct3D11::*,
        Dxgi::Common::DXGI_FORMAT_R32_UINT,
    },
    core::Interface,
};

use super::{
    Dx11Buffer, Dx11Device, Dx11Pipeline, Dx11Texture, Native,
    pipeline::{RenderState, State},
    resources::View,
};
use crate::{
    Buffer, CommandEncoder, IndexedIndirect, Queue, RenderGraph, Result, RhiError, Texture,
    graph::ResourceState,
};

pub struct Dx11Queue(pub(super) Rc<Native>);

pub struct Dx11Encoder {
    owner: Rc<Native>,
    graph: RenderGraph<ResourceId, Command>,
}

// Private handles have exactly one resource interface per allocation. Commands
// own the underlying buffers or their COM views, so IDs cannot be recycled
// while a recorded command still refers to the allocation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ResourceId(usize);

impl ResourceId {
    fn of(resource: &ID3D11Resource) -> Self {
        Self(resource.as_raw() as usize)
    }
}

enum Command {
    Copy(ID3D11Buffer, u32, ID3D11Buffer, u32, u32),
    Dispatch {
        shader: ID3D11ComputeShader,
        images: Option<Rc<super::resources::Images>>,
        output: ID3D11UnorderedAccessView,
        groups: [u32; 3],
    },
    Draw {
        state: RenderState,
        color: ID3D11RenderTargetView,
        depth: ID3D11DepthStencilView,
        extent: [u32; 2],
        indices: ID3D11Buffer,
        arguments: ID3D11Buffer,
        bytes: u32,
    },
}

impl Dx11Encoder {
    pub(super) fn new(owner: Rc<Native>) -> Self {
        Self {
            owner,
            graph: RenderGraph::new(),
        }
    }
}

impl CommandEncoder<Dx11Device> for Dx11Encoder {
    fn copy_words(
        &mut self,
        src: &Dx11Buffer,
        from: u32,
        dst: &Dx11Buffer,
        to: u32,
        count: u32,
    ) -> Result<()> {
        self.owner.check(&src.owner)?;
        self.owner.check(&dst.owner)?;
        crate::validate::copy_words(src, from, dst, to, count, src.raw == dst.raw)?;
        self.graph.push(
            Command::Copy(
                src.raw.clone(),
                from * 4,
                dst.raw.clone(),
                to * 4,
                count * 4,
            ),
            [
                (ResourceId::of(&src.raw), ResourceState::CopySrc),
                (ResourceId::of(&dst.raw), ResourceState::CopyDst),
            ],
        )?;
        Ok(())
    }
    fn dispatch(
        &mut self,
        pipeline: &Dx11Pipeline,
        storage: &Dx11Buffer,
        groups: [u32; 3],
    ) -> Result<()> {
        self.owner.check(&pipeline.owner)?;
        self.owner.check(&storage.owner)?;
        let State::Compute(shader, images) = &pipeline.state else {
            return Err(RhiError::Invalid("dispatch requires a compute pipeline"));
        };
        let output = storage
            .uav
            .as_ref()
            .ok_or(RhiError::Invalid("dispatch requires writable storage"))?;
        crate::validate::dispatch(pipeline, storage, groups)?;
        self.graph.push(
            Command::Dispatch {
                shader: shader.clone(),
                images: images.clone(),
                output: output.clone(),
                groups,
            },
            [(ResourceId::of(&storage.raw), ResourceState::StorageWrite)],
        )?;
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        pipeline: &Dx11Pipeline,
        color: &Dx11Texture,
        depth: &Dx11Texture,
        indices: &Dx11Buffer,
        arguments: &Dx11Buffer,
    ) -> Result<()> {
        for owner in [
            &pipeline.owner,
            &color.owner,
            &depth.owner,
            &indices.owner,
            &arguments.owner,
        ] {
            self.owner.check(owner)?;
        }
        let State::Render(state) = &pipeline.state else {
            return Err(RhiError::Invalid("draw requires a render pipeline"));
        };
        let (View::Color(rtv), View::Depth(dsv)) = (&color.view, &depth.view) else {
            return Err(RhiError::Invalid("draw requires RGBA8 and D32 targets"));
        };
        crate::validate::draw(pipeline, color, depth, indices, arguments)?;
        self.graph.push(
            Command::Draw {
                state: state.clone(),
                color: rtv.clone(),
                depth: dsv.clone(),
                extent: color.extent(),
                indices: indices.raw.clone(),
                arguments: arguments.raw.clone(),
                bytes: arguments.size_bytes(),
            },
            [
                (ResourceId::of(&color.raw), ResourceState::ColorTarget),
                (ResourceId::of(&depth.raw), ResourceState::DepthWrite),
                (ResourceId::of(&indices.raw), ResourceState::Index),
                (ResourceId::of(&arguments.raw), ResourceState::Indirect),
            ],
        )?;
        Ok(())
    }
}

impl Queue<Dx11Device> for Dx11Queue {
    fn submit(&self, encoder: Dx11Encoder) -> Result<()> {
        self.0.check(&encoder.owner)?;
        let ctx = &self.0.context;
        for pass in encoder.graph.into_passes() {
            // The immediate context orders GPU accesses. End conflicting
            // bindings explicitly before reusing a UAV or attachment. This
            // includes compute-generated indirect arguments consumed by IA.
            let mut detach_targets = false;
            for barrier in pass.barriers {
                // SAFETY: slot zero is the only UAV in the baseline binding
                // layout. A null view detaches it without resetting counters.
                unsafe {
                    match barrier.before {
                        Some(ResourceState::StorageWrite) => {
                            ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None)
                        }
                        Some(ResourceState::ColorTarget | ResourceState::DepthWrite) => {
                            detach_targets = true;
                        }
                        _ => {}
                    }
                }
            }
            if detach_targets {
                // SAFETY: null target and depth bindings detach both views.
                unsafe {
                    ctx.OMSetRenderTargets(None, None);
                }
            }
            pass.command.execute(ctx);
        }
        // SAFETY: exclusive immediate context access. Detach all resources at
        // the graph boundary before staging copies or another submission.
        unsafe {
            ctx.ClearState();
            self.0.device.GetDeviceRemovedReason()?;
        }
        self.0.check_validation()
    }

    fn read_buffer(&self, buffer: &Dx11Buffer) -> Result<Vec<u32>> {
        self.0.read_buffer(buffer)
    }

    fn read_texture(&self, texture: &Dx11Texture) -> Result<Vec<u8>> {
        self.0.read_texture(texture)
    }
}

impl Command {
    fn execute(self, ctx: &ID3D11DeviceContext) {
        match self {
            Self::Copy(src, from, dst, to, len) => {
                let region = D3D11_BOX {
                    left: from,
                    right: from + len,
                    top: 0,
                    bottom: 1,
                    front: 0,
                    back: 1,
                };
                // SAFETY: checked same-device, distinct live buffers with in-bounds byte ranges.
                unsafe {
                    ctx.CopySubresourceRegion(&dst, 0, to, 0, 0, &src, 0, Some(&region));
                }
            }
            Self::Dispatch {
                shader,
                images,
                output,
                groups: [x, y, z],
            } => {
                // SAFETY: the encoder validated device identity, group limits
                // and UAV support. One view is live for the single slot.
                unsafe {
                    ctx.CSSetShader(&shader, None);
                    ctx.CSSetUnorderedAccessViews(0, 1, Some(&Some(output)), None);
                    if let Some(images) = &images {
                        ctx.CSSetShaderResources(1, Some(&images.views));
                        ctx.CSSetSamplers(2, Some(&images.samplers));
                    }
                    ctx.Dispatch(x, y, z);
                    // Detach every SRV and sampler before the next material set.
                    if images.is_some() {
                        ctx.CSSetShaderResources(1, Some(&[const { None }; 20]));
                        ctx.CSSetSamplers(2, Some(&[const { None }; 4]));
                    }
                }
            }
            Self::Draw {
                state,
                color,
                depth,
                extent: [width, height],
                indices,
                arguments,
                bytes,
            } => {
                let viewport = D3D11_VIEWPORT {
                    Width: width as f32,
                    Height: height as f32,
                    MaxDepth: 1.0,
                    ..Default::default()
                };
                // SAFETY: all COM objects belong to this context's device. Both
                // targets match the viewport. The R32 index buffer and complete
                // 20-byte indirect records are retained until the last draw.
                unsafe {
                    ctx.OMSetRenderTargets(Some(&[Some(color.clone())]), &depth);
                    ctx.ClearRenderTargetView(&color, &[0.0; 4]);
                    ctx.ClearDepthStencilView(&depth, D3D11_CLEAR_DEPTH.0, 0.0, 0);
                    ctx.OMSetDepthStencilState(&state.depth, 0);
                    ctx.RSSetState(&state.raster);
                    ctx.RSSetViewports(Some(&[viewport]));
                    ctx.VSSetShader(&state.vertex, None);
                    ctx.PSSetShader(&state.pixel, None);
                    ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    ctx.IASetIndexBuffer(&indices, DXGI_FORMAT_R32_UINT, 0);
                    for offset in (0..bytes).step_by(IndexedIndirect::WORDS * 4) {
                        ctx.DrawIndexedInstancedIndirect(&arguments, offset);
                    }
                }
            }
        }
    }
}
