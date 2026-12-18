use std::{rc::Rc, slice};

use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};

use super::{Native, output};
use crate::{Buffer, BufferKind, Result, RhiError, Texture, TextureFormat};

pub struct Dx11Buffer {
    pub(super) owner: Rc<Native>,
    pub(super) raw: ID3D11Buffer,
    pub(super) uav: Option<ID3D11UnorderedAccessView>,
    kind: BufferKind,
    size: u32,
}

impl Buffer for Dx11Buffer {
    fn kind(&self) -> BufferKind {
        self.kind
    }
    fn size_bytes(&self) -> u32 {
        self.size
    }
}

pub struct Dx11Texture {
    pub(super) owner: Rc<Native>,
    pub(super) raw: ID3D11Texture2D,
    pub(super) view: View,
    desc: D3D11_TEXTURE2D_DESC,
}

pub(super) enum View {
    Color(ID3D11RenderTargetView),
    Depth(ID3D11DepthStencilView),
}

impl Texture for Dx11Texture {
    fn format(&self) -> TextureFormat {
        match self.view {
            View::Color(_) => TextureFormat::Rgba8Unorm,
            View::Depth(_) => TextureFormat::Depth32Float,
        }
    }
    fn extent(&self) -> [u32; 2] {
        [self.desc.Width, self.desc.Height]
    }
}

impl Native {
    pub(super) fn buffer(self: &Rc<Self>, kind: BufferKind, words: &[u32]) -> Result<Dx11Buffer> {
        let size = crate::validate::buffer(kind, words)?;
        self.reserve(kind, size, Some(words))
    }
    pub(super) fn reserve(
        self: &Rc<Self>,
        kind: BufferKind,
        size: u32,
        words: Option<&[u32]>,
    ) -> Result<Dx11Buffer> {
        let (bind, misc) = match kind {
            BufferKind::Index => (D3D11_BIND_INDEX_BUFFER, 0),
            BufferKind::Storage | BufferKind::Indirect => {
                let mut flags = D3D11_RESOURCE_MISC_BUFFER_ALLOW_RAW_VIEWS.0;
                if kind == BufferKind::Indirect {
                    flags |= D3D11_RESOURCE_MISC_DRAWINDIRECT_ARGS.0;
                }
                (
                    D3D11_BIND_UNORDERED_ACCESS | D3D11_BIND_SHADER_RESOURCE,
                    flags as u32,
                )
            }
        };
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size,
            BindFlags: bind.0 as u32,
            MiscFlags: misc,
            ..Default::default()
        };
        let initial = words.map(|words| D3D11_SUBRESOURCE_DATA {
            pSysMem: words.as_ptr().cast(),
            ..Default::default()
        });
        let mut buffer = None;
        // SAFETY: ByteWidth equals the size of the slice if present. D3D11
        // copies it before returning and does not retain the pointer.
        unsafe {
            self.device.CreateBuffer(
                &desc,
                initial.as_ref().map(std::ptr::from_ref),
                Some(&mut buffer),
            )?;
        }
        let raw = output(buffer)?;
        let uav = if kind == BufferKind::Index {
            None
        } else {
            let view = D3D11_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D11_UAV_DIMENSION_BUFFER,
                Anonymous: D3D11_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D11_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: size / 4,
                        Flags: D3D11_BUFFER_UAV_FLAG_RAW.0 as u32,
                    },
                },
            };
            let mut uav = None;
            // SAFETY: a raw UAV spans exactly ByteWidth / 4 32-bit elements.
            // The union arm matches the descriptor's BUFFER dimension.
            unsafe {
                self.device
                    .CreateUnorderedAccessView(&raw, Some(&view), Some(&mut uav))?;
            }
            Some(output(uav)?)
        };
        Ok(Dx11Buffer {
            owner: self.clone(),
            raw,
            uav,
            kind,
            size,
        })
    }

    pub(super) fn texture(
        self: &Rc<Self>,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Dx11Texture> {
        crate::validate::texture(width, height)?;
        let (format, bind) = match format {
            TextureFormat::Rgba8Unorm => (DXGI_FORMAT_R8G8B8A8_UNORM, D3D11_BIND_RENDER_TARGET),
            TextureFormat::Depth32Float => (DXGI_FORMAT_D32_FLOAT, D3D11_BIND_DEPTH_STENCIL),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BindFlags: bind.0 as u32,
            ..Default::default()
        };
        let raw = self.texture_2d(&desc)?;
        let view = if bind == D3D11_BIND_RENDER_TARGET {
            let mut view = None;
            // SAFETY: typed single-level RGBA target supports its default RTV.
            unsafe {
                self.device
                    .CreateRenderTargetView(&raw, None, Some(&mut view))?;
            }
            let view = output(view)?;
            // SAFETY: this context owns the new RTV. Initialize before any CPU read.
            unsafe {
                self.context.ClearRenderTargetView(&view, &[0.0; 4]);
            }
            View::Color(view)
        } else {
            let mut view = None;
            // SAFETY: single-level D32_FLOAT supports its default depth view.
            unsafe {
                self.device
                    .CreateDepthStencilView(&raw, None, Some(&mut view))?;
            }
            let view = output(view)?;
            // SAFETY: clear only depth on this device's depth-only view.
            unsafe {
                self.context
                    .ClearDepthStencilView(&view, D3D11_CLEAR_DEPTH.0, 0.0, 0);
            }
            View::Depth(view)
        };
        Ok(Dx11Texture {
            owner: self.clone(),
            raw,
            view,
            desc,
        })
    }

    fn texture_2d(&self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        // SAFETY: the single-subresource default or staging descriptor is live
        // and neither usage requires an initial data pointer.
        unsafe {
            self.device
                .CreateTexture2D(desc, None, Some(&mut texture))?;
        }
        output(texture)
    }

    pub(super) fn read_texture(self: &Rc<Self>, texture: &Dx11Texture) -> Result<Vec<u8>> {
        self.check(&texture.owner)?;
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            BindFlags: 0,
            // Staging surfaces cannot be depth-stencil targets. Copy the
            // compatible R32 family verbatim without normalizing the values.
            Format: match texture.view {
                View::Depth(_) => DXGI_FORMAT_R32_TYPELESS,
                View::Color(_) => texture.desc.Format,
            },
            ..texture.desc
        };
        let staging = self.texture_2d(&desc)?;
        self.read_rows(&texture.raw, &staging, desc.Width * 4, desc.Height)
    }

    pub(super) fn read_buffer(self: &Rc<Self>, buffer: &Dx11Buffer) -> Result<Vec<u32>> {
        self.check(&buffer.owner)?;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: buffer.size,
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut staging = None;
        // SAFETY: staging has the exact byte size of a live source buffer.
        unsafe {
            self.device.CreateBuffer(&desc, None, Some(&mut staging))?;
        }
        let staging = output(staging)?;
        let data = self.read_rows(&buffer.raw, &staging, buffer.size, 1)?;
        Ok(data
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect())
    }

    fn read_rows(
        &self,
        src: &ID3D11Resource,
        dst: &ID3D11Resource,
        row_bytes: u32,
        rows: u32,
    ) -> Result<Vec<u8>> {
        let mut result = Vec::with_capacity(row_bytes as usize * rows as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: callers supply distinct, same-sized, copy-compatible resources
        // on this device. Blocking Map waits for the copy into CPU-readable storage.
        unsafe {
            self.context.CopyResource(dst, src);
            self.context
                .Map(dst, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let valid = !mapped.pData.is_null() && (rows == 1 || mapped.RowPitch >= row_bytes);
        if valid {
            for y in 0..rows {
                // SAFETY: row_bytes is the source buffer length or four bytes
                // per texel. Each mapped row is live until Unmap. Exclude padding.
                unsafe {
                    let row = mapped
                        .pData
                        .cast::<u8>()
                        .add(y as usize * mapped.RowPitch as usize);
                    result.extend_from_slice(slice::from_raw_parts(row, row_bytes as usize));
                }
            }
        }
        // SAFETY: the only successful Map above is paired with this Unmap,
        // including on invalid output. No mapped slice escapes the loop.
        unsafe {
            self.context.Unmap(dst, 0);
        }
        if !valid {
            return Err(RhiError::Driver("invalid staging map"));
        }
        Ok(result)
    }
}

pub(super) struct Images {
    // t1 and t6..t12. The empty slots share binding numbers with s2..s5.
    pub views: [Option<ID3D11ShaderResourceView>; 20],
    pub samplers: [Option<ID3D11SamplerState>; 4],
}

impl Native {
    pub(super) fn allocate_array(
        &self,
        images: &crate::TextureArray,
    ) -> Result<ID3D11ShaderResourceView> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: images.width,
            Height: images.height,
            ArraySize: images.layers,
            MipLevels: images.mip_levels,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let srv = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: desc.Format,
            ViewDimension: windows::Win32::Graphics::Direct3D::D3D_SRV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_SRV {
                    MipLevels: images.mip_levels,
                    ArraySize: images.layers,
                    ..Default::default()
                },
            },
        };
        let (mut texture, mut view) = (None, None);
        // SAFETY: validated dimensions, and the typed array view retains the
        // image. ArrayUpload exposes the view only after the last row.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut texture))?;
            self.device
                .CreateShaderResourceView(&output(texture)?, Some(&srv), Some(&mut view))?;
        }
        output(view)
    }

    pub(super) fn upload_images(&self, images: Vec<super::Dx11Array>) -> Result<Images> {
        let mut views: [Option<ID3D11ShaderResourceView>; 20] = Default::default();
        for (image, index) in images
            .into_iter()
            .zip(crate::MATERIAL_REGISTERS.map(|i| i as usize - 1))
        {
            views[index] = Some(image.1);
        }
        let mut samplers = [None, None, None, None];
        let address = |wrap| {
            if wrap {
                D3D11_TEXTURE_ADDRESS_WRAP
            } else {
                D3D11_TEXTURE_ADDRESS_CLAMP
            }
        };
        let level = self.settings.sampler_level();
        for (mask, sampler) in samplers.iter_mut().enumerate() {
            let desc = D3D11_SAMPLER_DESC {
                Filter: if level > 1 {
                    D3D11_FILTER_ANISOTROPIC
                } else {
                    D3D11_FILTER_MIN_MAG_MIP_LINEAR
                },
                AddressU: address(mask & 1 != 0),
                AddressV: address(mask & 2 != 0),
                AddressW: address(false),
                MaxAnisotropy: u32::from(level),
                MaxLOD: f32::MAX,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                ..Default::default()
            };
            // SAFETY: D3D copies the immutable descriptor into this output slot.
            unsafe {
                self.device.CreateSamplerState(&desc, Some(sampler))?;
            }
        }
        Ok(Images { views, samplers })
    }
}
