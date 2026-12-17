//! Exercise real Win32 surfaces in a dedicated process so debug layers are
//! enabled before the first device. Never use WARP to claim hardware coverage.
#![cfg(windows)]
#![forbid(unsafe_code)]

use anyhow::{Context, Result, ensure};
use openbve_rhi::{
    Adapter, AdapterPreference, BufferKind, CommandEncoder, PresentDevice, Queue, Shader,
    WindowHandle, dx11::Dx11Device, dx12::Dx12Device, vulkan::VulkanDevice,
};
use std::sync::Arc;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

fn present<D: PresentDevice>(events: &ActiveEventLoop, device: D) -> Result<()> {
    ensure!(device.capabilities().adapter == Adapter::Hardware);
    eprintln!("{} {:?}", std::any::type_name::<D>(), device.adapter_info());
    let window = Arc::new(
        events.create_window(
            Window::default_attributes()
                .with_inner_size(PhysicalSize::new(96, 64))
                .with_visible(false),
        )?,
    );
    const FRAGMENT: &str = include_str!("../src/desktop/compose.wgsl");
    let mut chain = device.create_swapchain(
        WindowHandle::new(window.clone())?,
        Shader::new(FRAGMENT, "blit"),
    )?;
    // Run the same function into a test-only destination to verify exact
    // pixels without reading a swapchain image owned by the window system.
    let check = format!(
        "{}{}",
        FRAGMENT.replace("storage,read", "storage,read_write"),
        "
        @compute @workgroup_size(8,8)
        fn verify(@builtin(global_invocation_id) id:vec3u) {
            let end=arrayLength(&data)-8u;
            let w=data[end];
            if id.x<w && id.y<data[end+1] { data[id.y*w+id.x]=compose(id.xy); }
        }"
    );
    let pipe = device.create_compute_pipeline(Shader::new(&check, "verify"))?;
    let mut sizes = Vec::new();
    for size in [[96u32, 64u32], [133, 81], [96, 64]] {
        let _ = window.request_inner_size(PhysicalSize::new(size[0], size[1]));
        let actual = window.inner_size();
        let [w, h] = [actual.width, actual.height];
        sizes.push([w, h]);
        let mut data = vec![0; (w * h) as usize];
        data.extend([0xff0000ff, 0xff00ff00, 0xffff0000, 0]); // 2x2 RGBA, last pixel is sky
        data.extend([w, h, 2, 2, 1, w, 0, w * h]);
        let buf = device.create_buffer(BufferKind::Storage, &data)?;
        let mut commands = device.create_encoder();
        commands.dispatch(&pipe, &buf, [w.div_ceil(8), h.div_ceil(8), 1])?;
        device.queue().submit(commands)?;
        device.present(&mut chain, &buf, [w, h])?;
        device.present(&mut chain, &buf, [w, h])?;
        let result = device.queue().read_buffer(&buf)?;
        let at = |x: u32, y: u32| result[(y * w + x) as usize];
        assert_eq!(at(0, 0), 0xff24170c);
        assert_eq!(at(w / 2 - 1, 0), 0xff0000ff);
        assert_eq!(at(w / 2 + 1, 0), 0xff00ff00);
        assert_eq!(at(w / 2 - 1, h - 1), 0xffff0000);
        assert_eq!(at(w / 2 + 1, h - 1), 0xffedc594);
    }
    ensure!(
        sizes[0] != sizes[1] && sizes[0] == sizes[2],
        "resize failed {sizes:?}"
    );
    Ok(())
}

fn exercise(events: &ActiveEventLoop) -> Result<()> {
    let hardware = AdapterPreference::Hardware;
    present(events, Dx11Device::new_with_validation(hardware)?).context("DX11 flip model")?;
    present(events, Dx12Device::new_with_validation(hardware)?).context("DX12 flip model")?;
    present(events, VulkanDevice::new_with_validation(hardware)?).context("Vulkan WSI")
}

#[derive(Default)]
struct Smoke(Option<Result<()>>);
impl ApplicationHandler for Smoke {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        self.0 = Some(exercise(events));
        events.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
fn hardware_windows_present_resize_and_reuse() -> Result<()> {
    if std::env::var_os("OPENBVE_TEST_SWAPCHAINS").is_none() {
        eprintln!(
            "Set OPENBVE_TEST_SWAPCHAINS=1 to require a Windows desktop and all three physical backends"
        );
        return Ok(());
    }
    let mut test = Smoke::default();
    EventLoop::builder()
        .with_any_thread(true)
        .build()?
        .run_app(&mut test)?;
    test.0.context("window event loop never resumed")?
}
