//! Shared Direct3D adapter policy and windowed flip-discard presentation.
use crate::{AdapterInfo, Buffer, BufferKind, Result, RhiError, WindowHandle};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Graphics::Dxgi::{Common::*, *},
        System::Threading::WaitForSingleObject,
    },
    core::{IUnknown, Interface},
};

pub(crate) fn factory() -> Result<IDXGIFactory4> {
    // SAFETY: the runtime creates a reference-counted factory with the requested IID.
    Ok(unsafe { CreateDXGIFactory2(Default::default())? })
}

/// Try every physical adapter in OS high-performance order before considering WARP.
pub(crate) fn hardware<T>(
    factory: &IDXGIFactory4,
    preference: crate::AdapterPreference,
    mut open: impl FnMut(&IDXGIAdapter1) -> Result<T>,
) -> Result<T> {
    let preferred = factory.cast::<IDXGIFactory6>().ok();
    let mut failure = RhiError::Unavailable("no physical DXGI adapter".into());
    let mut physical_index = 0;
    for ordinal in 0..u32::MAX {
        // SAFETY: the factory validates the ordinal and returns a new COM reference.
        let result = unsafe {
            if let Some(factory) = &preferred {
                factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                    ordinal,
                    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                )
            } else {
                factory.EnumAdapters1(ordinal)
            }
        };
        let adapter = match result {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        // SAFETY: adapter is live. Reject software and remote-display adapters.
        let flags = unsafe { adapter.GetDesc1()? }.Flags;
        if flags & (DXGI_ADAPTER_FLAG_SOFTWARE | DXGI_ADAPTER_FLAG_REMOTE).0 as u32 != 0 {
            continue;
        }
        if let crate::AdapterPreference::HardwareIndex(index) = preference {
            if index == physical_index {
                return open(&adapter);
            }
            physical_index += 1;
            continue;
        }
        match open(&adapter) {
            Ok(device) => return Ok(device),
            Err(e) => failure = e,
        }
    }
    Err(failure)
}

pub(crate) fn info(adapter: &IDXGIAdapter1, validation: bool) -> Result<AdapterInfo> {
    // SAFETY: DXGI writes the complete description and packed UMD file version.
    let (desc, version) = unsafe {
        (
            adapter.GetDesc1()?,
            adapter.CheckInterfaceSupport(&IDXGIDevice::IID),
        )
    };
    let end = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    let driver = match version {
        Ok(v) => format!(
            "{}.{}.{}.{}",
            (v >> 48) as u16,
            (v >> 32) as u16,
            (v >> 16) as u16,
            v as u16
        ),
        Err(_) => "unreported by DXGI".into(),
    };
    let name = String::from_utf16_lossy(&desc.Description[..end]);
    let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    if let Ok(local) = adapter.cast::<IDXGIAdapter3>() {
        // SAFETY: node zero is the default device node and memory is a writable ABI record.
        unsafe {
            let _ = local.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory);
        }
    }
    let mut hardware = crate::HardwareCapabilities::probe(
        desc.VendorId,
        &name,
        desc.DedicatedVideoMemory as u64,
        memory.Budget,
    );
    hardware.device_id = desc.DeviceId;
    Ok(AdapterInfo {
        hardware,
        name,
        driver,
        vram_bytes: desc.DedicatedVideoMemory as u64,
        validation,
    })
}

/// Fill the OS usage and budget fields for both segment groups.
pub(crate) fn query_memory(adapter: &IDXGIAdapter3, report: &mut crate::MemoryReport) {
    let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    let mut shared = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: node zero is the default device node and both records are
    // writable ABI structs. Failures leave the zeroed defaults in place.
    unsafe {
        let _ = adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local);
        let _ = adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut shared);
    }
    report.local_usage = local.CurrentUsage;
    report.local_budget = local.Budget;
    report.nonlocal_usage = shared.CurrentUsage;
    report.nonlocal_budget = shared.Budget;
}

pub(crate) struct Chain {
    pub raw: IDXGISwapChain3,
    latency: HANDLE,
    flags: DXGI_SWAP_CHAIN_FLAG,
    present: (u32, DXGI_PRESENT),
    extent: [u32; 2],
    _window: WindowHandle,
}

impl Drop for Chain {
    fn drop(&mut self) {
        // SAFETY: DXGI transfers the waitable handle to this unique owner.
        unsafe {
            if !self.latency.is_invalid() {
                let _ = CloseHandle(self.latency);
            }
        }
    }
}

fn present_options(vsync: bool, tearing_supported: bool) -> (u32, DXGI_PRESENT) {
    match (vsync, tearing_supported) {
        (true, _) => (1, DXGI_PRESENT::default()),
        (false, true) => (0, DXGI_PRESENT_ALLOW_TEARING),
        (false, false) => (0, DXGI_PRESENT::default()),
    }
}

impl Chain {
    pub fn new(device_or_queue: &IUnknown, window: WindowHandle, vsync: bool) -> Result<Self> {
        Self::create(window, vsync, true, |factory, hwnd, desc| {
            // SAFETY: DXGI validates the HWND and queue or D3D11 device.
            Ok(unsafe {
                factory
                    .CreateSwapChainForHwnd(device_or_queue, hwnd, desc, None, None)?
                    .cast()?
            })
        })
    }
    pub fn create(
        window: WindowHandle,
        vsync: bool,
        waitable: bool,
        create: impl FnOnce(&IDXGIFactory4, HWND, &DXGI_SWAP_CHAIN_DESC1) -> Result<IDXGISwapChain3>,
    ) -> Result<Self> {
        let factory = factory()?;
        let hwnd = HWND(window.hwnd.get() as *mut _);
        let mut allow = 0i32;
        // SAFETY: CheckFeatureSupport expects a Win32 BOOL for ALLOW_TEARING.
        let tearing = factory.cast::<IDXGIFactory5>().is_ok_and(|f| unsafe {
            f.CheckFeatureSupport(
                DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                (&raw mut allow).cast(),
                size_of_val(&allow) as u32,
            )
            .is_ok()
                && allow != 0
        });
        let mut flags = if waitable {
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT
        } else {
            DXGI_SWAP_CHAIN_FLAG::default()
        };
        let present = present_options(vsync, tearing);
        if present.1 == DXGI_PRESENT_ALLOW_TEARING {
            flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING;
        }
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: flags.0 as u32,
            ..Default::default()
        };
        // SAFETY: DXGI validates the HWND and chooses its initial client size.
        // D3D11 supplies the device, D3D12 the direct queue. Stay windowed for VRR.
        unsafe {
            let raw = create(&factory, hwnd, &desc)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let desc = raw.GetDesc1()?;
            let latency = if waitable {
                raw.SetMaximumFrameLatency(2)?;
                raw.GetFrameLatencyWaitableObject()
            } else {
                HANDLE::default()
            };
            if waitable && latency.is_invalid() {
                return Err(RhiError::Driver("DXGI frame latency handle"));
            }
            Ok(Self {
                raw,
                latency,
                flags,
                present,
                _window: window,
                extent: [desc.Width, desc.Height],
            })
        }
    }

    pub fn begin(&mut self, buffer: &impl Buffer, extent: [u32; 2]) -> Result<bool> {
        self.begin_with(buffer, extent, || Ok(()))
    }
    pub fn begin_with(
        &mut self,
        buffer: &impl Buffer,
        extent: [u32; 2],
        before_resize: impl FnOnce() -> Result<()>,
    ) -> Result<bool> {
        let [width, height] = extent;
        if extent.contains(&0) {
            return Ok(false);
        }
        crate::validate::texture(width, height)?;
        if buffer.kind() != BufferKind::Storage {
            return Err(RhiError::Invalid("expected presentation storage"));
        }
        // SAFETY: callers retire all pending backbuffer references before
        // resizing. Preserve flags across resize. Bound the wait
        // so an occluded window can service messages even when no frame is due.
        unsafe {
            if self.extent != extent {
                before_resize()?;
                self.raw
                    .ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, self.flags)?;
                self.extent = extent;
            }
            if self.latency.is_invalid() {
                return Ok(true);
            }
            let previous = crate::profile::switch(crate::profile::Pass::Wait);
            let status = WaitForSingleObject(self.latency, 100);
            crate::profile::switch(previous);
            match status {
                WAIT_OBJECT_0 => Ok(true),
                WAIT_TIMEOUT => Ok(false),
                _ => Err(RhiError::Driver("DXGI frame latency wait failed")),
            }
        }
    }

    pub fn flip(&self) -> Result<()> {
        let (interval, flags) = self.present;
        // SAFETY: the current backbuffer is unbound and in PRESENT state.
        unsafe {
            self.raw.Present(interval, flags).ok()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AdapterPreference, CommandEncoder, Device, Queue, Shader, TextureArray, dx11::Dx11Device,
        dx12::Dx12Device,
    };

    #[test]
    fn tearing_requires_support_and_unsynchronised_presentation() {
        let no_flags = DXGI_PRESENT::default();
        assert_eq!(present_options(true, true), (1, no_flags));
        assert_eq!(present_options(true, false), (1, no_flags));
        assert_eq!(
            present_options(false, true),
            (0, DXGI_PRESENT_ALLOW_TEARING)
        );
        assert_eq!(present_options(false, false), (0, no_flags));
    }

    // Deliberately non-aligned rows and two differently colored layers.
    // Distinguish mip offsets from base level offsets and check all samplers.
    fn check_mip_upload(device: impl Device) -> Result<()> {
        eprintln!("Direct3D material test {:?}", device.adapter_info());
        let rgba = [
            [255, 0, 0, 255].repeat(15),
            [0, 255, 0, 255].repeat(2),
            vec![0, 0, 255, 255],
            [0, 255, 255, 255].repeat(15),
            [255, 0, 255, 255].repeat(2),
            vec![255, 255, 0, 255],
        ]
        .concat();
        let images = TextureArray {
            width: 5,
            height: 3,
            layers: 2,
            mip_levels: 3,
            rgba,
        };
        let source = "
            @group(0) @binding(0) var<storage, read_write> output:array<u32>;
            @group(0) @binding(1) var image:texture_2d_array<f32>;
            @group(0) @binding(2) var cc:sampler;
            @group(0) @binding(3) var wc:sampler;
            @group(0) @binding(4) var cw:sampler;
            @group(0) @binding(5) var ww:sampler;
            @compute @workgroup_size(1) fn sample_mips() {
                output[0] = pack4x8unorm(textureSampleLevel(image,cc,vec2f(0.5),0,1.));
                output[1] = pack4x8unorm(textureSampleLevel(image,wc,vec2f(0.5),0,2.));
                output[2] = pack4x8unorm(textureSampleLevel(image,cw,vec2f(0.5),1,0.));
                output[3] = pack4x8unorm(textureSampleLevel(image,ww,vec2f(0.5),1,2.));
            }";
        let pipeline =
            device.create_sampled_pipeline(Shader::new(source, "sample_mips"), &images)?;
        let storage = device.create_buffer(BufferKind::Storage, &[0; 4])?;
        let mut encoder = device.create_encoder();
        encoder.dispatch(&pipeline, &storage, [1; 3])?;
        drop(pipeline);
        device.queue().submit(encoder)?;
        assert_eq!(
            device.queue().read_buffer(&storage)?,
            [0xff00ff00, 0xffff0000, 0xffffff00, 0xff00ffff]
        );
        Ok(())
    }

    #[test]
    fn presentation_shader_compiles_for_both_backends() -> Result<()> {
        use crate::shader::{self, Stage};
        let dxc = shader::find_dxc().ok_or(RhiError::Compile("DXC unavailable".into()))?;
        for (stage, entry) in [(Stage::Vertex, "fullscreen"), (Stage::Fragment, "blit")] {
            let source = if stage == Stage::Vertex {
                shader::FULLSCREEN
            } else {
                shader::TEST_BLIT
            };
            let shader = shader::translate(source, stage, entry)?;
            if stage == Stage::Fragment {
                for hlsl in [&shader.sm5, &shader.sm6] {
                    assert!(hlsl.source.contains("register(t0)"));
                }
            }
            let dxil = shader.compile_dxil(&dxc)?;
            assert!(dxil.windows(4).any(|chunk| chunk == b"DXIL"));
            shader::compile_sm5(shader, stage)?;
        }
        Ok(())
    }

    fn check_buckets(device: impl Device) -> Result<()> {
        let mut declarations = String::from(
            "
            @group(0) @binding(0) var<storage, read_write> output:array<u32>;
            @group(0) @binding(2) var cc:sampler;
            @group(0) @binding(3) var wc:sampler;
            @group(0) @binding(4) var cw:sampler;
            @group(0) @binding(5) var ww:sampler;",
        );
        let mut body = String::from("@compute @workgroup_size(1) fn buckets() {");
        let mut arrays = Vec::new();
        let mut expected = Vec::new();
        for (i, binding) in crate::MATERIAL_REGISTERS.into_iter().enumerate() {
            let color = [15 * i as u8, 128, 0, 255];
            arrays.push(TextureArray {
                width: i as u32 + 1,
                height: 1,
                layers: 1,
                mip_levels: 1,
                rgba: color.repeat(i + 1),
            });
            expected.push(u32::from_le_bytes(color));
            let sampler = ["cc", "wc", "cw", "ww"][i % 4];
            declarations.push_str(&format!(
                "@group(0) @binding({binding}) var tex{i}:texture_2d_array<f32>;"
            ));
            body.push_str(&format!(
                "output[{i}] = pack4x8unorm(textureSampleLevel(tex{i},{sampler},vec2f(0.5),0,0.));"
            ));
        }
        let source = declarations + &body + "}";
        let pipeline = device.create_material_pipeline(Shader::new(&source, "buckets"), &arrays)?;
        let storage =
            device.create_buffer(BufferKind::Storage, &[0; crate::MATERIAL_REGISTERS.len()])?;
        let mut encoder = device.create_encoder();
        encoder.dispatch(&pipeline, &storage, [1; 3])?;
        drop(pipeline);
        device.queue().submit(encoder)?;
        assert_eq!(device.queue().read_buffer(&storage)?, expected);
        Ok(())
    }

    #[test]
    fn sixteen_material_arrays_use_distinct_descriptors() -> Result<()> {
        check_buckets(Dx11Device::new_with_validation(AdapterPreference::Auto)?)?;
        check_buckets(Dx12Device::new_with_validation(AdapterPreference::Auto)?)
    }

    #[test]
    fn odd_mips_and_retained_array_views() -> Result<()> {
        check_mip_upload(Dx11Device::new_with_validation(AdapterPreference::Auto)?)?;
        check_mip_upload(Dx12Device::new_with_validation(AdapterPreference::Auto)?)
    }
}
