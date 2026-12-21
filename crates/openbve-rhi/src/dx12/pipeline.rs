use super::*;
use crate::shader::{self, Stage};

#[derive(Clone)]
pub struct Dx12Pipeline {
    pub(super) owner: Rc<Native>,
    pub(super) state: ID3D12PipelineState,
    pub(super) kind: PipelineKind,
    pub(super) images: Option<Rc<[resources::Images]>>,
}
impl Pipeline for Dx12Pipeline {
    fn kind(&self) -> PipelineKind {
        self.kind
    }
}

// SM6.6 shaders can directly index the global view heap on tier 3 devices.
// Root slots 0..2 retain the UAV, indirect and DXR bindings. Slot 3 is
// the first material array (t1), slot 4 is the presenter (t0).
// Slots 5..19 provide independently allocated material arrays (t6..t20).
pub(super) fn root(
    device: &ID3D12Device,
    bindless: bool,
    settings: crate::GraphicsSettings,
) -> Result<ID3D12RootSignature> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let materials = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        BaseShaderRegister: 1,
        NumDescriptors: 1,
        ..Default::default()
    };
    let frame = D3D12_DESCRIPTOR_RANGE {
        BaseShaderRegister: 0,
        ..materials
    };
    let table = |range: *const D3D12_DESCRIPTOR_RANGE| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: 1,
                pDescriptorRanges: range,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let mut parameters = vec![
        table(&range),
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 4,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 1,
                    RegisterSpace: 0,
                    Num32BitValues: 1,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        table(&materials),
        table(&frame),
    ];
    let extras = crate::MATERIAL_REGISTERS[1..]
        .iter()
        .map(|&register| D3D12_DESCRIPTOR_RANGE {
            BaseShaderRegister: register,
            ..materials
        })
        .collect::<Vec<_>>();
    parameters.extend(extras.iter().map(|extra| table(extra)));
    let address = |wrap| {
        if wrap {
            D3D12_TEXTURE_ADDRESS_MODE_WRAP
        } else {
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP
        }
    };
    let level = settings.sampler_level();
    let samplers = [0u32, 1, 2, 3].map(|mask| D3D12_STATIC_SAMPLER_DESC {
        Filter: if level > 1 {
            D3D12_FILTER_ANISOTROPIC
        } else {
            D3D12_FILTER_MIN_MAG_MIP_LINEAR
        },
        AddressU: address(mask & 1 != 0),
        AddressV: address(mask & 2 != 0),
        AddressW: address(false),
        MaxAnisotropy: u32::from(level),
        MaxLOD: f32::MAX,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        ShaderRegister: 2 + mask,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        ..Default::default()
    });
    let mut flags = D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT;
    if bindless {
        flags |= D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED;
    }
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        Flags: flags,
    };
    let mut blob = None;
    // SAFETY: parameter and range live through serialization. The byte
    // slice only borrows the returned immutable blob during creation.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = output(blob)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
        Ok(device.CreateRootSignature(0, bytes)?)
    }
}

fn bytecode(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: bytes.as_ptr().cast(),
        BytecodeLength: bytes.len(),
    }
}

impl Native {
    pub(super) fn ray_pipeline(self: &Rc<Self>) -> Result<Dx12Pipeline> {
        if let Some(state) = self.ray_pipeline.get() {
            return Ok(Dx12Pipeline {
                owner: self.clone(),
                images: None,
                kind: PipelineKind::Compute,
                state: state.clone(),
            });
        }
        let pipeline = self.compute_bytecode(&shader::ray_dxil()?)?;
        let _ = self.ray_pipeline.set(pipeline.state.clone());
        Ok(pipeline)
    }
    fn compile(&self, input: Shader<'_>, stage: Stage) -> Result<Vec<u8>> {
        let kind = if stage == Stage::Vertex {
            shader::ShaderKind::Dx12Vertex
        } else {
            shader::ShaderKind::Standard
        };
        shader::resolve_dxil(kind, stage, input)
    }

    pub(super) fn repack_pipeline(self: &Rc<Self>) -> Result<ID3D12PipelineState> {
        if let Some(state) = self.repack.get() {
            return Ok(state.clone());
        }
        let pipeline = self.compute(Shader::new(include_str!("repack.wgsl"), "repack"))?;
        let _ = self.repack.set(pipeline.state.clone());
        Ok(pipeline.state)
    }

    pub(super) fn graphics(
        self: &Rc<Self>,
        vertex: Shader<'_>,
        fragment: Shader<'_>,
    ) -> Result<Dx12Pipeline> {
        let vs = self.compile(vertex, Stage::Vertex)?;
        let ps = self.compile(fragment, Stage::Fragment)?;
        self.graphics_state(&vs, &ps, true)
    }

    pub(super) fn graphics_state(
        self: &Rc<Self>,
        vs: &[u8],
        ps: &[u8],
        depth: bool,
    ) -> Result<Dx12Pipeline> {
        let target = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let stencil = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(self.root.clone())),
            VS: bytecode(vs),
            PS: bytecode(ps),
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            SampleMask: u32::MAX,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BlendState: D3D12_BLEND_DESC {
                RenderTarget: [target; 8],
                ..Default::default()
            },
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: depth.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_GREATER_EQUAL,
                FrontFace: stencil,
                BackFace: stencil,
                ..Default::default()
            },
            NumRenderTargets: 1,
            DSVFormat: if depth {
                DXGI_FORMAT_D32_FLOAT
            } else {
                DXGI_FORMAT_UNKNOWN
            },
            ..Default::default()
        };
        desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
        let key = crate::pso::pipeline_hash(&[
            b"dx12_gs",
            &[
                u8::from(depth),
                u8::from(self.caps.bindless),
                self.settings.sampler_level(),
            ],
            vs,
            ps,
        ]);
        let result = if let Some(pso) = &self.pso {
            pso.borrow_mut()
                .load_or_create_graphics(&self.device, &mut desc, key)
        } else {
            // SAFETY: both shader slices and root signature outlive PSO creation.
            unsafe {
                self.device
                    .CreateGraphicsPipelineState(&desc)
                    .map_err(Into::into)
            }
        };
        // SAFETY: balance the explicit COM clone in `desc.pRootSignature` even on failure.
        unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
        let state = result?;
        Ok(Dx12Pipeline {
            owner: self.clone(),
            images: None,
            kind: PipelineKind::Render,
            state,
        })
    }

    pub(super) fn compute(self: &Rc<Self>, compute: Shader<'_>) -> Result<Dx12Pipeline> {
        let cs = self.compile(compute, Stage::Compute)?;
        self.compute_bytecode(&cs)
    }

    pub(super) fn compute_bytecode(self: &Rc<Self>, cs: &[u8]) -> Result<Dx12Pipeline> {
        let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(self.root.clone())),
            CS: bytecode(cs),
            ..Default::default()
        };
        let key = crate::pso::pipeline_hash(&[
            b"dx12_cs",
            &[u8::from(self.caps.bindless), self.settings.sampler_level()],
            cs,
        ]);
        let result = if let Some(pso) = &self.pso {
            pso.borrow_mut()
                .load_or_create_compute(&self.device, &mut desc, key)
        } else {
            // SAFETY: bytecode remains live until the synchronous call returns.
            unsafe {
                self.device
                    .CreateComputePipelineState(&desc)
                    .map_err(Into::into)
            }
        };
        // SAFETY: release the one reference owned by this descriptor exactly once.
        unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
        let state = result?;
        Ok(Dx12Pipeline {
            owner: self.clone(),
            images: None,
            kind: PipelineKind::Compute,
            state,
        })
    }
}
