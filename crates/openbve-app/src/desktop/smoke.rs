//! Exercise Engine::view through the native window path with real lighting,
//! temporal history, HUD metadata and spare buffer reuse.
use super::{Engine, Output};
use crate::{Graphics, Sources, demo_route, demo_train, sound::Soundscape};
use anyhow::{Context, Result, ensure};
use openbve_render::lighting::LitRenderer;
use openbve_rhi::{
    AccelerationDevice, AdapterPreference, PresentDevice, WindowHandle, dx11::Dx11Device,
    dx12::Dx12Device, vulkan::VulkanDevice,
};
use openbve_sim::Train;
use std::sync::Arc;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    window::{Window, WindowId},
};

fn exercise<D: AccelerationDevice + PresentDevice>(
    events: &ActiveEventLoop,
    device: D,
) -> Result<()> {
    exercise_mode(events, device, Default::default())
}
fn exercise_mode<D: AccelerationDevice + PresentDevice>(
    events: &ActiveEventLoop,
    device: D,
    temporal: openbve_rhi::TemporalOptions,
) -> Result<()> {
    eprintln!(
        "Testing {} {:?}",
        std::any::type_name::<D>(),
        device.adapter_info()
    );
    let route = Arc::new(demo_route()?);
    let train = Train::new(demo_train()?, 0., 0.)?;
    // Frame generation can be suppressed for hidden DXGI surfaces.
    let window = Arc::new(
        events.create_window(
            Window::default_attributes()
                .with_title("ModernBVE DX12 presentation test")
                .with_visible(temporal.generation != openbve_rhi::Generation::Off),
        )?,
    );
    // Exercise the UI-only swapchain as well as the subsequent scene path.
    {
        let mut surface = crate::launcher::Screen::new()?;
        let mut chain =
            device.create_swapchain(WindowHandle::new(window.clone())?, super::FRAGMENT)?;
        let size = window.inner_size();
        let extent = [size.width, size.height];
        for (text, dpi) in [
            ("OpenBVE", 1.),
            ("東鐵線  香港", 1.25),
            ("日本語", 1.5),
            ("OpenBVE", 2.),
        ] {
            let ui = &mut surface.ui;
            ui.begin(extent);
            ui.scale = crate::ui::ScaleChoice::Windows.resolve(dpi);
            ui.rect([0, 0, 80, 42], 0x102030);
            ui.push([10, 0, 40, 12]);
            ui.push([16, 0, 54, 12]);
            ui.fill([0, 0, 70, 15], 0xffffff, 128);
            ui.pop();
            ui.pop();
            ui.text(3, 14, text, 16, false, 0xffffff);
            let scale = ui.scale;
            let buffer = surface.upload(&device)?;
            device.present(&mut chain, buffer, extent)?;
            let pixels = crate::ui::capture(&device, buffer, extent, 0)?;
            let px = |v| scale.physical(v) as usize;
            let (left, right) = (px(16), px(50));
            assert_eq!(pixels[left - 1], 0xff302010);
            assert_eq!(pixels[left], 0xff989088);
            assert_eq!(pixels[right - 1], pixels[left]);
            assert_eq!(pixels[right], pixels[left - 1]);
            ensure!(
                (px(15) as u32..px(38) as u32)
                    .flat_map(|row| (row * size.width)..(row * size.width + px(75) as u32))
                    .filter(|&p| pixels[p as usize] & 0xff > 128)
                    .count()
                    > 40,
                "missing glyph coverage for {text}"
            );
        }
    }
    let mode = std::env::var("MODERNBVE_TEST_RT")
        .unwrap_or_else(|_| "auto".into())
        .parse()?;
    let mut renderer = LitRenderer::new(&device, mode)?;
    renderer.set_shadow_resolution(64)?;
    let extent = [96, 54];
    let display = Graphics {
        inspector: crate::scene::inspect::Inspector::new(
            "enhanced",
            &crate::Config::default(),
            8,
            1,
            64,
        ),
        presenter: None,
        #[cfg(windows)]
        progress: None,
        renderer,
        sources: Sources {
            bc7: false,
            legacy_lighting: true,
            temporal,
            viewing: Default::default(),
            sounds: Default::default(),
            ui_scale: crate::ui::ScaleChoice::Windows,
            route: None,
            train: None,
            consist: None,
            live_panel: false,
            budget: 64 << 20,
            page_target: 32 << 20,
        },
        resident: None,
        device: &device,
        route: route.clone(),
        streaming: Default::default(),
        overlay: Default::default(),
        extent,
        last_camera: None,
        previous: Vec::new(),
        cab_draws: Vec::new(),
    };
    let mut engine = Engine::new(
        &route,
        train,
        None,
        Soundscape::new(None)?,
        Box::new(display),
        extent,
        device.adapter_info().name.clone(),
    );
    let start = std::time::Instant::now();
    while !engine.preload(window.clone())? {
        ensure!(start.elapsed().as_secs() < 60, "loading timeout");
    }
    use winit::keyboard::KeyCode::*;
    for key in [Pause, Escape, Enter] {
        engine.menu_key(key)?;
    }
    ensure!(!engine.ui.paused(), "Resume left the pause latch set");
    for key in [Escape, ArrowDown, Enter, ArrowDown, Enter] {
        engine.menu_key(key)?;
    }
    ensure!(!engine.ui.paused(), "station menu did not resume");
    let mut sizes = vec![
        (640, 360, Some(60.)),
        (333, 203, None),
        (333, 203, Some(45.)),
        (640, 360, None),
    ];
    if temporal.enabled() {
        sizes = vec![(1280, 720, Some(60.)); 125];
        sizes.extend([(1600, 900, Some(60.)); 4]);
    }
    let mut interpolated = false;
    if temporal.generation == openbve_rhi::Generation::Dlss {
        // DLSS-G suspends interpolation in background windows. Request
        // focus only in this explicitly enabled foreground hardware test.
        window.focus_window();
    }
    for (w, h, fps) in sizes {
        let requested = PhysicalSize::new(w, h);
        if window.inner_size() != requested {
            let _ = window.request_inner_size(requested);
        }
        let actual = window.inner_size();
        engine.advance(1. / 60.)?;
        let view = engine.view(Output::Window {
            handle: WindowHandle::new(window.clone())?,
            dpi: window.scale_factor(),
            extent: [actual.width, actual.height],
            fps,
        })?;
        ensure!(
            view.pixels.is_empty(),
            "interactive frame returned CPU pixels"
        );
        interpolated |= device.vendor_presents() > 1;
    }
    if temporal.generation == openbve_rhi::Generation::Dlss {
        ensure!(
            interpolated,
            "DLSS-G presented no additional frames (test window focused: {})",
            window.has_focus()
        );
    }
    Ok(())
}

#[derive(Default)]
struct Smoke(Option<Result<()>>);
impl ApplicationHandler for Smoke {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let hardware = AdapterPreference::Hardware;
        self.0 = Some((|| {
            if let Ok(up) = std::env::var("MODERNBVE_TEST_UPSCALER") {
                let fg = std::env::var("MODERNBVE_TEST_FG").unwrap_or_else(|_| "off".into());
                let mode = openbve_rhi::TemporalOptions::parse(&up, &fg)?;
                let settings = openbve_rhi::GraphicsSettings {
                    vsync: false,
                    anisotropy: 8,
                };
                let device = Dx12Device::with_temporal(
                    hardware,
                    std::env::var_os("MODERNBVE_TEST_VALIDATION").is_some(),
                    settings,
                    mode,
                )?;
                return exercise_mode(events, device, mode);
            }
            let sync = openbve_rhi::GraphicsSettings {
                vsync: true,
                anisotropy: 8,
            };
            exercise(
                events,
                VulkanDevice::new_with_settings(hardware, true, sync)?,
            )
            .context("Vulkan engine")?;
            exercise(events, Dx11Device::new_with_settings(hardware, true, sync)?)
                .context("DX11 engine")?;
            exercise(events, Dx12Device::new_with_settings(hardware, true, sync)?)
                .context("DX12 engine")
        })());
        events.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
fn simulator_presents_without_cpu_pixels() -> Result<()> {
    if std::env::var_os("OPENBVE_TEST_SWAPCHAINS").is_none() {
        return Ok(());
    }
    let _gpu = crate::GPU_TEST
        .lock()
        .map_err(|_| anyhow::anyhow!("GPU test aborted"))?;
    let mut smoke = Smoke::default();
    EventLoop::builder()
        .with_any_thread(true)
        .build()?
        .run_app(&mut smoke)?;
    smoke.0.context("window event loop never resumed")?
}
