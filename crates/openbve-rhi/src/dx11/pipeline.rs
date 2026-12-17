use std::rc::Rc;
use windows::Win32::Graphics::Direct3D11::*;

use super::{Native, output};
use crate::{
    Pipeline, PipelineKind, Result, Shader,
    shader::{self, Stage},
};

pub struct Dx11Pipeline {
    pub(super) owner: Rc<Native>,
    pub(super) state: State,
}

pub(super) enum State {
    Render(RenderState),
    Compute(ID3D11ComputeShader, Option<Rc<super::resources::Images>>),
}

#[derive(Clone)]
pub(super) struct RenderState {
    pub vertex: ID3D11VertexShader,
    pub pixel: ID3D11PixelShader,
    pub depth: ID3D11DepthStencilState,
    pub raster: ID3D11RasterizerState,
}

impl Pipeline for Dx11Pipeline {
    fn kind(&self) -> PipelineKind {
        match self.state {
            State::Render(_) => PipelineKind::Render,
            State::Compute(..) => PipelineKind::Compute,
        }
    }
}

fn compile(input: Shader<'_>, stage: Stage) -> Result<Vec<u8>> {
    shader::compile_sm5(crate::validate::shader(input, stage)?, stage)
}

impl Native {
    pub(super) fn compute_pipeline(self: &Rc<Self>, shader: Shader<'_>) -> Result<Dx11Pipeline> {
        let code = compile(shader, Stage::Compute)?;
        self.compute_bytecode(&code, None)
    }

    pub(super) fn compute_bytecode(
        self: &Rc<Self>,
        code: &[u8],
        images: Option<Rc<super::resources::Images>>,
    ) -> Result<Dx11Pipeline> {
        let mut cs = None;
        // SAFETY: the blob contains live cs_5_0 bytecode and no dynamic linkage.
        unsafe {
            self.device.CreateComputeShader(code, None, Some(&mut cs))?;
        }
        Ok(Dx11Pipeline {
            owner: self.clone(),
            state: State::Compute(output(cs)?, images),
        })
    }

    pub(super) fn render_pipeline(
        self: &Rc<Self>,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Dx11Pipeline> {
        let vs = compile(vertex, Stage::Vertex)?;
        let ps = compile(fragment, Stage::Fragment)?;
        Ok(Dx11Pipeline {
            owner: self.clone(),
            state: State::Render(self.render_state(&vs, &ps, true)?),
        })
    }

    pub(super) fn render_state(&self, vs: &[u8], ps: &[u8], depth: bool) -> Result<RenderState> {
        let depth_desc = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: depth.into(),
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D11_COMPARISON_GREATER_EQUAL,
            ..Default::default()
        };
        let raster_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        };
        let (mut vertex, mut pixel, mut depth, mut raster) = (None, None, None, None);
        // SAFETY: shader bytecode matches each stage. Descriptors and disjoint
        // output slots remain live while the device copies the immutable state.
        unsafe {
            self.device
                .CreateVertexShader(vs, None, Some(&mut vertex))?;
            self.device.CreatePixelShader(ps, None, Some(&mut pixel))?;
            self.device
                .CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            self.device
                .CreateRasterizerState(&raster_desc, Some(&mut raster))?;
        }
        Ok(RenderState {
            vertex: output(vertex)?,
            pixel: output(pixel)?,
            depth: output(depth)?,
            raster: output(raster)?,
        })
    }
}
