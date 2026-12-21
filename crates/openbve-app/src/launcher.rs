//! Original formMain panels on the simulator's presentation device.
mod form;
use crate::ui::{self, Ui};
use anyhow::{Context, Result};
pub(crate) use form::Form;
use openbve_rhi::Buffer;
use openbve_rhi::{BufferKind, CommandEncoder, Device, PresentDevice, Queue, WindowHandle};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{Ime, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{ModifiersState, PhysicalKey},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::{Window, WindowId},
};

pub enum Action {
    Close,
    Start(PathBuf, PathBuf, bool),
}
pub struct Screen<D: Device> {
    pub ui: Ui,
    storage: Option<D::Buffer>,
    sent: usize,
}
impl<D: Device> Screen<D> {
    pub fn new() -> Result<Self> {
        Ok(Self {
            ui: Ui::new()?,
            storage: None,
            sent: 0,
        })
    }
    /// Atlas grows from the left, triangle commands from the right.
    /// Neither the existing glyph texels nor a full frame are resent.
    pub fn upload(&mut self, device: &D) -> Result<&D::Buffer> {
        let n = self.ui.pixels.len();
        let len = self.ui.batch.size_words();
        if self
            .storage
            .as_ref()
            .is_none_or(|s| ((s.size_bytes() / 4) as usize) < n + len)
        {
            self.storage = Some(
                device
                    .create_buffer(BufferKind::Storage, &vec![0; (n + len).next_power_of_two()])?,
            );
            self.sent = 0;
        }
        let target = self.storage.as_ref().context("UI storage")?;
        let offset = target.size_bytes() / 4 - len as u32;
        let mut metadata = self.ui.batch.finish([0, 0], offset, 0xfff0f0f0);
        metadata.push(0);
        let batch = device.create_buffer(BufferKind::Storage, &metadata)?;
        let mut enc = device.create_encoder();
        if n > self.sent {
            let delta = device.create_buffer(BufferKind::Storage, &self.ui.pixels[self.sent..])?;
            enc.copy_words(&delta, 0, target, self.sent as u32, (n - self.sent) as u32)?;
        }
        enc.copy_words(&batch, 0, target, offset, len as u32)?;
        device.queue().submit(enc)?;
        self.sent = n;
        Ok(target)
    }
}
struct AboutWindow<D: PresentDevice> {
    // Drop swapchain before the OS window handle it presents to.
    chain: D::Swapchain,
    screen: Screen<D>,
    window: Arc<Window>,
    view: form::AboutView,
    mouse: [f64; 2],
    mods: ModifiersState,
    requested_scale: ui::Scale,
    click: Option<(Instant, [i32; 2])>,
}

struct ImageWindow<D: PresentDevice> {
    // Drop swapchain before the OS window handle it presents to.
    chain: D::Swapchain,
    screen: Screen<D>,
    window: Arc<Window>,
    image: Arc<image::RgbaImage>,
    generation: u64,
    requested_scale: ui::Scale,
    close_requested: bool,
}

struct Launcher<'a, D: PresentDevice> {
    device: &'a D,
    screen: Screen<D>,
    form: Form,
    chain: Option<D::Swapchain>,
    window: Option<Arc<Window>>,
    about: Option<AboutWindow<D>>,
    image_popup: Option<ImageWindow<D>>,
    error: Option<anyhow::Error>,
    mods: ModifiersState,
    mouse: [f64; 2],
    requested_scale: ui::Scale,
    click: Option<(Instant, [i32; 2])>,
    ime_enabled: bool,
}
const MINIMUM: [u32; 2] = [859, 661];

fn window_size(
    window: &Window,
    requested: ui::Scale,
    minimum_logical: [u32; 2],
    logical: [u32; 2],
) -> (PhysicalSize<u32>, PhysicalSize<u32>) {
    let available = window.current_monitor().map_or([8192, 8192], |monitor| {
        let size = monitor.size();
        let dpi = monitor.scale_factor();
        [
            size.width.saturating_sub((16. * dpi) as u32),
            size.height.saturating_sub((88. * dpi) as u32),
        ]
    });
    let scale = requested.fit(available, minimum_logical);
    let scaled = |i: usize, n: u32| (scale.physical(n as i32) as u32).min(available[i]).max(1);
    let minimum = PhysicalSize::new(scaled(0, minimum_logical[0]), scaled(1, minimum_logical[1]));
    let size = PhysicalSize::new(
        scaled(0, logical[0]).max(minimum.width),
        scaled(1, logical[1]).max(minimum.height),
    );
    (minimum, size)
}

fn launcher_size(
    window: &Window,
    requested: ui::Scale,
    logical: [u32; 2],
) -> (PhysicalSize<u32>, PhysicalSize<u32>) {
    window_size(window, requested, MINIMUM, logical)
}

impl<D: PresentDevice> Launcher<'_, D> {
    fn create(&mut self, events: &ActiveEventLoop) -> Result<()> {
        let size = |key, default| {
            self.form
                .options
                .get("display", key)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(default)
                .min(8192)
        };
        let logical = [
            size("mainmenuWidth", 875).saturating_sub(16),
            size("mainmenuHeight", 700).saturating_sub(39),
        ];
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title("ModernBVE")
                    .with_window_icon(Some(crate::ui::window_icon()?))
                    .with_visible(false),
            )?,
        );
        self.requested_scale =
            ui::ScaleChoice::read(&self.form.options).resolve(window.scale_factor());
        let (min, size) = launcher_size(&window, self.requested_scale, logical);
        window.set_min_inner_size(Some(min));
        let _ = window.request_inner_size(size);
        self.screen.ui.scale = self.requested_scale.fit([size.width, size.height], MINIMUM);
        self.chain = Some(
            self.device
                .create_swapchain(WindowHandle::new(window.clone())?, crate::desktop::FRAGMENT)?,
        );
        window.set_visible(true);
        window.request_redraw();
        self.window = Some(window);
        Ok(())
    }
    fn sync_about(&mut self, events: &ActiveEventLoop) -> Result<()> {
        if !self.form.about {
            if self.about.take().is_some()
                && let Some(main) = &self.window
            {
                main.focus_window();
            }
            return Ok(());
        }
        if let Some(about) = &mut self.about {
            if about.view.lang_code() != self.form.lang_code() {
                about.view.set_language(self.form.lang_clone());
                about.window.set_title(&about.view.title());
                about.window.request_redraw();
            }
            if std::mem::take(&mut self.form.about_focus) {
                about.window.set_minimized(false);
                about.window.focus_window();
                about.window.request_redraw();
            }
            return Ok(());
        }
        self.form.about_focus = false;
        let view = self.form.about_view();
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(view.title())
                    .with_window_icon(Some(crate::ui::window_icon()?))
                    .with_visible(false),
            )?,
        );
        let requested_scale =
            ui::ScaleChoice::read(&self.form.options).resolve(window.scale_factor());
        let (min, size) = window_size(
            &window,
            requested_scale,
            form::ABOUT_MINIMUM,
            form::ABOUT_DEFAULT,
        );
        window.set_min_inner_size(Some(min));
        let _ = window.request_inner_size(size);
        if let Some(main) = &self.window
            && let Ok(pos) = main.outer_position()
        {
            let outer = main.outer_size();
            let dx = outer.width.saturating_sub(size.width) as i32 / 2;
            let dy = outer.height.saturating_sub(size.height) as i32 / 2;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(
                (pos.x + dx).max(0),
                (pos.y + dy).max(0),
            ));
        }
        let mut screen = Screen::new()?;
        screen.ui.scale = requested_scale.fit([size.width, size.height], form::ABOUT_MINIMUM);
        let chain = self
            .device
            .create_swapchain(WindowHandle::new(window.clone())?, crate::desktop::FRAGMENT)?;
        window.set_visible(true);
        window.focus_window();
        window.request_redraw();
        self.about = Some(AboutWindow {
            chain,
            screen,
            window,
            view,
            mouse: [0.; 2],
            mods: ModifiersState::empty(),
            requested_scale,
            click: None,
        });
        Ok(())
    }
    fn about_event(&mut self, e: WindowEvent) -> Result<()> {
        let Some(about) = &mut self.about else {
            return Ok(());
        };
        let [x, y] = about.screen.ui.scale.pointer(about.mouse);
        let redraw = matches!(
            &e,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Resized(_)
                | WindowEvent::Focused(_)
                | WindowEvent::Occluded(false)
        );
        match e {
            WindowEvent::CloseRequested => about.view.close_requested = true,
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                let current = about.window.inner_size();
                let logical = about
                    .screen
                    .ui
                    .scale
                    .extent([current.width, current.height])
                    .map(|n| n as u32);
                about.requested_scale =
                    ui::ScaleChoice::read(&self.form.options).resolve(scale_factor);
                let (min, new_size) = window_size(
                    &about.window,
                    about.requested_scale,
                    form::ABOUT_MINIMUM,
                    logical,
                );
                about.window.set_min_inner_size(Some(min));
                if !about.window.is_maximized() {
                    let _ = inner_size_writer.request_inner_size(new_size);
                }
                about.click = None;
                about.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let size = about.window.inner_size();
                let extent = [size.width, size.height];
                if extent.contains(&0) {
                    return Ok(());
                }
                let ui = &mut about.screen.ui;
                let requested =
                    ui::ScaleChoice::read(&self.form.options).resolve(about.window.scale_factor());
                if about.requested_scale != requested {
                    let logical = ui.scale.extent(extent).map(|n| n as u32);
                    about.requested_scale = requested;
                    let (min, new_size) =
                        window_size(&about.window, requested, form::ABOUT_MINIMUM, logical);
                    about.window.set_min_inner_size(Some(min));
                    if !about.window.is_maximized() {
                        let _ = about.window.request_inner_size(new_size);
                    }
                    about.click = None;
                    about.window.request_redraw();
                    return Ok(());
                }
                ui.begin(extent);
                ui.scale = requested.fit(extent, form::ABOUT_MINIMUM);
                let [width, height] = ui.scale.extent(extent);
                let [px, py] = ui.scale.pointer(about.mouse);
                about.view.move_to(px, py);
                about.view.draw(ui, width, height);
                let buf = about.screen.upload(self.device)?;
                about.window.pre_present_notify();
                self.device.present(&mut about.chain, buf, extent)?;
            }
            WindowEvent::CursorMoved { position, .. } => {
                about.mouse = [position.x, position.y];
                let [px, py] = about.screen.ui.scale.pointer(about.mouse);
                about.view.move_to(px, py);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if state.is_pressed() {
                    let double = about.click.take().is_some_and(|(time, [a, b])| {
                        time.elapsed().as_millis() < 450 && (a - x).abs() + (b - y).abs() < 6
                    });
                    if !double {
                        about.click = Some((Instant::now(), [x, y]));
                    }
                    about.view.click(x, y, double, about.mods.shift_key());
                } else {
                    about.view.release();
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state,
                ..
            } if state.is_pressed() => about.view.right_click(x, y),
            WindowEvent::MouseWheel { delta, .. } => about.view.wheel(match delta {
                MouseScrollDelta::LineDelta(_, v) => v.round() as i32,
                MouseScrollDelta::PixelDelta(p) if p.y == 0. => 0,
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            }),
            WindowEvent::Focused(false) => {
                about.mods = ModifiersState::empty();
                about.view.release();
                about.click = None;
            }
            WindowEvent::ModifiersChanged(m) => about.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    about.view.key(
                        code,
                        crate::desktop::modifier_bits(about.mods)
                            | if cfg!(target_os = "macos")
                                && about.mods.super_key()
                                && about.view.has_text_focus()
                            {
                                2
                            } else {
                                0
                            },
                    );
                }
            }
            _ => {}
        }
        if redraw && !about.view.close_requested {
            about.window.request_redraw();
        }
        Ok(())
    }
    fn sync_image_popup(&mut self, events: &ActiveEventLoop) -> Result<()> {
        let Some(req) = self.form.image_popup.clone() else {
            if self.image_popup.take().is_some()
                && let Some(main) = &self.window
            {
                main.focus_window();
            }
            return Ok(());
        };
        if let Some(popup) = &mut self.image_popup {
            if popup.generation != req.generation {
                popup.image = req.image;
                popup.generation = req.generation;
                popup.screen = Screen::new()?;
                popup.window.set_title(&req.title);
                popup.window.request_redraw();
            }
            if std::mem::take(&mut self.form.image_popup_focus) {
                popup.window.set_minimized(false);
                popup.window.focus_window();
                popup.window.request_redraw();
            }
            return Ok(());
        }
        self.form.image_popup_focus = false;
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(&req.title)
                    .with_window_icon(Some(crate::ui::window_icon()?))
                    .with_visible(false),
            )?,
        );
        let requested_scale =
            ui::ScaleChoice::read(&self.form.options).resolve(window.scale_factor());
        let (min, size) = window_size(
            &window,
            requested_scale,
            form::IMAGE_MINIMUM,
            form::IMAGE_DEFAULT,
        );
        window.set_min_inner_size(Some(min));
        let _ = window.request_inner_size(size);
        if let Some(main) = &self.window
            && let Ok(pos) = main.outer_position()
        {
            let outer = main.outer_size();
            let dx = outer.width.saturating_sub(size.width) as i32 / 2;
            let dy = outer.height.saturating_sub(size.height) as i32 / 2;
            window.set_outer_position(winit::dpi::PhysicalPosition::new(
                (pos.x + dx).max(0),
                (pos.y + dy).max(0),
            ));
        }
        let mut screen = Screen::new()?;
        screen.ui.scale = requested_scale.fit([size.width, size.height], form::IMAGE_MINIMUM);
        let chain = self
            .device
            .create_swapchain(WindowHandle::new(window.clone())?, crate::desktop::FRAGMENT)?;
        window.set_visible(true);
        window.focus_window();
        window.request_redraw();
        self.image_popup = Some(ImageWindow {
            chain,
            screen,
            window,
            image: req.image,
            generation: req.generation,
            requested_scale,
            close_requested: false,
        });
        Ok(())
    }
    fn image_event(&mut self, e: WindowEvent) -> Result<()> {
        let Some(popup) = &mut self.image_popup else {
            return Ok(());
        };
        let redraw = matches!(
            &e,
            WindowEvent::Resized(_) | WindowEvent::Focused(_) | WindowEvent::Occluded(false)
        );
        match e {
            WindowEvent::CloseRequested => popup.close_requested = true,
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(winit::keyboard::KeyCode::Escape) = event.physical_key {
                    popup.close_requested = true;
                }
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                let current = popup.window.inner_size();
                let logical = popup
                    .requested_scale
                    .fit([current.width, current.height], form::IMAGE_MINIMUM)
                    .extent([current.width, current.height])
                    .map(|n| n as u32);
                popup.requested_scale =
                    ui::ScaleChoice::read(&self.form.options).resolve(scale_factor);
                let (min, new_size) = window_size(
                    &popup.window,
                    popup.requested_scale,
                    form::IMAGE_MINIMUM,
                    logical,
                );
                popup.window.set_min_inner_size(Some(min));
                if !popup.window.is_maximized() {
                    let _ = inner_size_writer.request_inner_size(new_size);
                }
                popup.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let size = popup.window.inner_size();
                let extent = [size.width, size.height];
                if extent.contains(&0) {
                    return Ok(());
                }
                let ui = &mut popup.screen.ui;
                ui.begin(extent);
                ui.scale = ui::Scale::ONE;
                form::draw_image_popup(ui, &popup.image, extent[0] as i32, extent[1] as i32);
                let buf = popup.screen.upload(self.device)?;
                popup.window.pre_present_notify();
                self.device.present(&mut popup.chain, buf, extent)?;
            }
            _ => {}
        }
        if redraw && !popup.close_requested {
            popup.window.request_redraw();
        }
        Ok(())
    }
    fn event(&mut self, e: WindowEvent) -> Result<()> {
        let Some(window) = &self.window else {
            return Ok(());
        };
        let [x, y] = self.screen.ui.scale.pointer(self.mouse);
        let redraw = matches!(
            &e,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::Resized(_)
                | WindowEvent::Focused(_)
                | WindowEvent::Occluded(false)
        );
        match e {
            WindowEvent::CloseRequested => self.form.action = Some(Action::Close),
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                mut inner_size_writer,
            } => {
                let current = window.inner_size();
                let logical = self
                    .screen
                    .ui
                    .scale
                    .extent([current.width, current.height])
                    .map(|x| x as u32);
                self.requested_scale =
                    ui::ScaleChoice::read(&self.form.options).resolve(scale_factor);
                let (min, new_size) = launcher_size(window, self.requested_scale, logical);
                window.set_min_inner_size(Some(min));
                if !window.is_maximized() {
                    let _ = inner_size_writer.request_inner_size(new_size);
                }
                self.click = None;
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let size = window.inner_size();
                let extent = [size.width, size.height];
                if extent.contains(&0) {
                    return Ok(());
                }
                if self.screen.ui.reset_previews_if_full() {
                    self.screen.sent = 0;
                }
                let ui = &mut self.screen.ui;
                let requested =
                    ui::ScaleChoice::read(&self.form.options).resolve(window.scale_factor());
                if self.requested_scale != requested {
                    let logical = ui.scale.extent(extent).map(|n| n as u32);
                    self.requested_scale = requested;
                    let (min, new_size) = launcher_size(window, requested, logical);
                    window.set_min_inner_size(Some(min));
                    if !window.is_maximized() {
                        let _ = window.request_inner_size(new_size);
                    }
                    self.click = None;
                    window.request_redraw();
                    return Ok(());
                }
                ui.begin(extent);
                ui.scale = requested.fit(extent, MINIMUM);
                let [width, height] = ui.scale.extent(extent);
                let [x, y] = ui.scale.pointer(self.mouse);
                self.form.move_to(x, y);
                self.form.draw(ui, width, height)?;
                let buf = self.screen.upload(self.device)?;
                window.pre_present_notify();
                self.device.present(
                    self.chain.as_mut().context("missing form swapchain")?,
                    buf,
                    extent,
                )?;
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = [position.x, position.y];
                let [x, y] = self.screen.ui.scale.pointer(self.mouse);
                self.form.move_to(x, y);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if state.is_pressed() {
                    let double = self.click.take().is_some_and(|(time, [a, b])| {
                        time.elapsed().as_millis() < 450 && (a - x).abs() + (b - y).abs() < 6
                    });
                    if !double {
                        self.click = Some((Instant::now(), [x, y]));
                    }
                    self.form
                        .click_with_shift(x, y, double, self.mods.shift_key());
                } else {
                    self.form.release();
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state,
                ..
            } if state.is_pressed() => self.form.right_click(x, y),
            WindowEvent::MouseInput {
                button: MouseButton::Back,
                state,
                ..
            } if state.is_pressed() => self.form.mouse_back(),
            WindowEvent::MouseWheel { delta, .. } => self.form.wheel(match delta {
                MouseScrollDelta::LineDelta(_, v) => v.round() as i32,
                MouseScrollDelta::PixelDelta(p) if p.y == 0. => 0,
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            }),
            WindowEvent::Ime(Ime::Commit(text)) => self.form.ime(&text, true),
            WindowEvent::Ime(Ime::Preedit(text, _)) => self.form.ime(&text, false),
            WindowEvent::Focused(false) => {
                self.mods = ModifiersState::empty();
                self.form.release();
                self.click = None;
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.form.key(
                        code,
                        event.text.as_deref().unwrap_or(""),
                        crate::desktop::modifier_bits(self.mods)
                            | if cfg!(target_os = "macos")
                                && self.mods.super_key()
                                && (self.form.has_text_focus()
                                    || code == winit::keyboard::KeyCode::KeyL)
                            {
                                2
                            } else {
                                0
                            },
                    );
                }
            }
            _ => {}
        }
        let ime = self.form.ime_rect();
        if ime.is_some() != self.ime_enabled {
            self.ime_enabled = ime.is_some();
            window.set_ime_allowed(self.ime_enabled);
        }
        if let Some(r) = ime {
            let [x, y, w, h] = self.screen.ui.scale.rect(r);
            window.set_ime_cursor_area(
                winit::dpi::PhysicalPosition::new(x, y),
                PhysicalSize::new(w as u32, h as u32),
            );
        }
        if redraw {
            window.request_redraw();
        }
        Ok(())
    }
}
impl<D: PresentDevice> ApplicationHandler for Launcher<'_, D> {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(e) = self.create(events)
        {
            self.error = Some(e);
            events.exit();
        }
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if events.exiting() {
            return;
        }
        if self.about.as_ref().is_some_and(|a| a.window.id() == id) {
            if let Err(e) = self.about_event(event) {
                self.error = Some(e);
                self.about = None;
                self.image_popup = None;
                events.exit();
                return;
            }
            if self.about.as_ref().is_some_and(|a| a.view.close_requested) {
                self.about = None;
                self.form.about = false;
                if let Some(main) = &self.window {
                    main.focus_window();
                }
            }
            return;
        }
        if self
            .image_popup
            .as_ref()
            .is_some_and(|p| p.window.id() == id)
        {
            if let Err(e) = self.image_event(event) {
                self.error = Some(e);
                self.about = None;
                self.image_popup = None;
                events.exit();
                return;
            }
            if self.image_popup.as_ref().is_some_and(|p| p.close_requested) {
                self.image_popup = None;
                self.form.image_popup = None;
                if let Some(main) = &self.window {
                    main.focus_window();
                }
            }
            return;
        }
        if self.window.as_ref().is_none_or(|w| w.id() != id) {
            return;
        }
        if let Err(e) = self.event(event) {
            self.error = Some(e);
            self.about = None;
            self.image_popup = None;
            events.exit();
            return;
        }
        if self.form.action.is_some() {
            self.about = None;
            self.image_popup = None;
            events.exit();
            return;
        }
        if let Err(e) = self
            .sync_about(events)
            .and_then(|()| self.sync_image_popup(events))
        {
            self.error = Some(e);
            self.about = None;
            self.image_popup = None;
            events.exit();
        }
    }
    fn new_events(&mut self, _: &ActiveEventLoop, cause: winit::event::StartCause) {
        if matches!(cause, winit::event::StartCause::ResumeTimeReached { .. })
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(if self.form.needs_poll() {
            ControlFlow::wait_duration(Duration::from_millis(33))
        } else {
            ControlFlow::Wait
        });
    }
}
pub fn run<D: PresentDevice>(
    device: &D,
    backend: crate::Backend,
    events: &mut EventLoop<()>,
    customize: bool,
    updates: &mut crate::update::Updater,
) -> Result<Action> {
    std::fs::create_dir_all(ui::settings())?;
    let mut options = ui::options()?;
    crate::hardware::initial(&mut options, crate::hardware::current())?;
    let mut form = Form::new(options, ui::controls()?)?;
    form.updates = std::mem::take(updates);
    form.updates.startup(&form.options);
    form.graphics = format!("{backend:?} · {}", device.adapter_info().name);
    if customize {
        form.customize();
    }
    let mut launcher = Launcher {
        device,
        screen: Screen::new()?,
        form,
        chain: None,
        window: None,
        about: None,
        image_popup: None,
        error: None,
        mods: Default::default(),
        mouse: [0.; 2],
        requested_scale: ui::Scale::ONE,
        click: None,
        ime_enabled: false,
    };
    events.run_app_on_demand(&mut launcher)?;
    if let Some(e) = launcher.error {
        return Err(e);
    }
    launcher.form.finish_number();
    launcher
        .form
        .options
        .save(&ui::settings().join("options.cfg"))?;
    launcher
        .form
        .controls
        .save(&ui::settings().join("Default.controls"))?;
    *updates = launcher.form.updates;
    Ok(launcher.form.action.unwrap_or(Action::Close))
}
pub fn preview<D: Device>(
    device: &D,
    backend: crate::Backend,
    route: Option<&Path>,
    train: Option<&Path>,
    kind: &str,
    path: &Path,
) -> Result<()> {
    let mut options = ui::options()?;
    let lang = if kind.starts_with("options") {
        std::env::var("MODERNBVE_PREVIEW_LANGUAGE").unwrap_or_else(|_| "zh-HK".into())
    } else {
        "zh-HK".into()
    };
    options.set("language", "code", &lang)?;
    let hw = crate::hardware::current();
    crate::hardware::initial(&mut options, hw)?;
    if kind.starts_with("options") && std::env::var_os("MODERNBVE_PREVIEW_AUTO").is_some() {
        crate::hardware::preset(&mut options, hw, crate::hardware::auto(hw))?;
    }
    let mut form = Form::new(options, ui::controls()?)?;
    form.graphics = format!("{backend:?} · {}", device.adapter_info().name);
    if let Some(tab) = kind.strip_prefix("options") {
        form.options_preview(tab.parse::<usize>()? - 1);
    } else if kind.starts_with("start-") {
        form.preview_settings(
            kind,
            route.context("preview requires /route")?,
            train.context("preview requires /train")?,
        )?;
    } else if matches!(kind, "controls" | "about") {
        form.customize();
        form.key(winit::keyboard::KeyCode::Home, "", 0);
        form.about = kind == "about";
    } else {
        form.preview(
            route.context("preview requires /route")?,
            train.context("preview requires /train")?,
            kind == "gradient",
        )?;
    }
    let mut screen = Screen::new()?;
    let size = if kind == "about" {
        form::ABOUT_DEFAULT
    } else if kind.starts_with("options") {
        [859, 661]
    } else {
        [1200, 800]
    };
    screen.ui.begin(size);
    if kind == "about" {
        let mut about = form.about_view();
        about.draw(&mut screen.ui, size[0] as i32, size[1] as i32);
    } else {
        form.draw(&mut screen.ui, size[0] as i32, size[1] as i32)?;
    }
    let data = screen.upload(device)?;
    let pixels = ui::capture(device, data, size, 0)?;
    let bytes: Vec<_> = pixels.into_iter().flat_map(u32::to_le_bytes).collect();
    image::save_buffer_with_format(
        path,
        &bytes,
        size[0],
        size[1],
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    Ok(())
}
