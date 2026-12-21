use super::input::{Bindings, Command, Mode};
use crate::{Camera, Engine};
use anyhow::{Context, Result};
use openbve_rhi::{WindowHandle, desktop::controller_states};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{KeyEvent, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{Fullscreen, Window, WindowId},
};

// Graphics/Screen.cs selects a supported display mode by physical size.
// Keep the native borderless mode for Auto and unavailable combinations.
#[derive(Clone, Copy)]
struct DisplayMode {
    size: [u32; 2],
    bits: u16,
}
impl DisplayMode {
    fn read(options: &crate::Config) -> Self {
        let value = |key| {
            options
                .get("display", key)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        Self {
            size: [value("fullscreenWidth"), value("fullscreenHeight")],
            bits: u16::try_from(value("fullscreenBits")).unwrap_or(0),
        }
    }
    fn rank(self, size: [u32; 2], bits: u16, refresh: u32) -> Option<(bool, u32)> {
        (size == self.size).then_some((bits == self.bits, refresh))
    }
    fn resolve(self, window: &Window) -> Fullscreen {
        if !self.size.contains(&0)
            && let Some(monitor) = window.current_monitor()
        {
            if monitor.size() == self.size.into() {
                return Fullscreen::Borderless(Some(monitor));
            }
            if let Some((_, mode)) = monitor
                .video_modes()
                .filter_map(|m| {
                    let rank =
                        self.rank(m.size().into(), m.bit_depth(), m.refresh_rate_millihertz())?;
                    Some((rank, m))
                })
                .max_by_key(|(rank, _)| *rank)
            {
                return Fullscreen::Exclusive(mode);
            }
            eprintln!(
                "Fullscreen {}x{} unavailable, using native resolution",
                self.size[0], self.size[1]
            );
        }
        Fullscreen::Borderless(None)
    }
}

#[test]
fn fullscreen_uses_matching_pixel_mode_and_prefers_requested_depth() {
    let mode = DisplayMode::read(&crate::Config::parse(
        "[display]\nfullscreenWidth = 1920\nfullscreenHeight = 1080\nfullscreenBits = 32",
    ));
    assert_eq!(mode.rank([1280, 720], 32, 144000), None);
    let rank = |bits, hz| mode.rank([1920, 1080], bits, hz);
    assert!(rank(32, 60000) > rank(24, 144000));
    assert!(rank(32, 144000) > rank(32, 60000));
    assert_eq!(DisplayMode::read(&crate::Config::default()).size, [0, 0]);
}

struct Simulator<'a> {
    display_mode: DisplayMode,
    interval: Duration,
    low_cpu: bool,
    engine: Engine<'a>,
    window: Option<Arc<Window>>,
    error: Option<anyhow::Error>,
    input: Bindings,
    camera: Camera,
    menu_pointer: Option<[f64; 2]>,
    mouse_grab: bool,
    ui_scale: crate::ui::ScaleChoice,
    mouse_delta: [f64; 2],
    loaded: bool,
    next: crate::Next,
    last_frame: Instant,
    fps: f64,
    frame_log: Option<std::io::BufWriter<std::fs::File>>,
}

impl Simulator<'_> {
    fn grab(&mut self, enabled: bool) {
        use winit::window::CursorGrabMode;
        if let Some(window) = &self.window {
            if enabled {
                let _ = window
                    .set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined));
            } else {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
            }
            window.set_cursor_visible(!enabled);
        }
        self.mouse_grab = enabled;
        self.mouse_delta = [0.; 2];
    }
    fn execute(&mut self, event_loop: &ActiveEventLoop, command: Command) -> Result<()> {
        match command {
            Command::Drive(action) => self.engine.input(action)?,
            Command::ToggleHud => self.engine.ui.toggle_interface(),
            Command::Fps => self.engine.ui.show_fps ^= true,
            Command::Ats => self.engine.ui.ats_debug ^= true,
            Command::Backface => self.engine.ui.toggle_backface(),
            Command::RouteInfo => self.engine.ui.route_info.cycle(),
            Command::SwitchMenu => self.engine.toggle_switch_map()?,
            Command::Menu(_) if self.engine.ui.switch_map.is_some() => {
                self.engine.ui.switch_map = None
            }
            Command::Menu(key) => {
                use crate::overlay::Menu;
                use winit::keyboard::KeyCode::{Enter, Escape, NumpadEnter};
                let enter = matches!(key, Enter | NumpadEnter);
                let ui = &self.engine.ui;
                if ui.menu == Menu::Assign && key != Escape {
                    return Ok(());
                }
                if enter && ui.menu == Menu::Reset && ui.selected == 1 {
                    self.input.config = Some(openbve_formats::interface::Controls::read(
                        &crate::ui::asset().join("Controls/Default.controls"),
                    )?);
                    self.save_controls()?;
                    self.engine.ui.menu = Menu::Controls;
                    self.engine.ui.selected = 0;
                    return Ok(());
                }
                let jumping = enter && ui.menu == Menu::Jump && ui.selected != 0;
                if let Some(next) = self.engine.menu_key(key)? {
                    self.next = next;
                    event_loop.exit();
                } else if jumping {
                    self.loaded = !self.engine.needs_loading()?;
                }
                if self.engine.ui.menu != Menu::Hidden {
                    self.grab(false);
                }
            }
            Command::Fullscreen => {
                if let Some(window) = &self.window {
                    window.set_fullscreen(
                        window
                            .fullscreen()
                            .is_none()
                            .then(|| self.display_mode.resolve(window)),
                    );
                }
            }
            Command::Clock => self.engine.ui.clock ^= true,
            Command::Speed | Command::Gradient | Command::Distance
                if self.engine.ui.restricted_in_expert() => {}
            Command::Speed => self.engine.ui.speed = (self.engine.ui.speed + 1) % 3,
            Command::Gradient => self.engine.ui.gradient = (self.engine.ui.gradient + 1) % 4,
            Command::Distance => self.engine.ui.distance = (self.engine.ui.distance + 1) % 3,
            Command::Fast => self.engine.toggle_fast(),
            Command::CpuMode => {
                self.low_cpu ^= true;
                self.engine.ui.cpu(self.low_cpu);
            }
            Command::Quit => {
                self.engine.ui.menu = crate::overlay::Menu::Quit;
                self.engine.ui.selected = 0;
            }
        }
        Ok(())
    }

    fn save_controls(&mut self) -> Result<()> {
        let config = self.input.config.as_ref().context("no controls")?;
        std::fs::create_dir_all(crate::ui::settings())?;
        config.save(&crate::ui::settings().join("Default.controls"))?;
        self.engine.ui.commands = commands(config);
        Ok(())
    }
    fn redraw(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame);
        self.last_frame = now;
        if self.loaded
            && !self.engine.ui.console.open
            && self.engine.ui.options.is_none()
            && self.window.as_ref().is_some_and(|w| w.has_focus())
        {
            self.input.mode = Mode::from_ui(&self.engine.ui);
            for command in self.input.sample_devices(&controller_states(), self.camera) {
                self.execute(event_loop, command)?;
            }
        }

        if self.engine.ui.paused() {
            self.input.stop_camera();
            if self.mouse_grab {
                self.grab(false);
            }
        }
        let Some(window) = &self.window else {
            return Ok(());
        };
        let size = self.engine.benchmark.map_or_else(
            || window.inner_size(),
            |(_, _, [w, h])| winit::dpi::PhysicalSize::new(w, h),
        );
        if size.width == 0
            || size.height == 0
            || (self.engine.benchmark.is_none() && window.is_minimized() == Some(true))
        {
            return Ok(());
        }
        if self.loaded {
            self.engine.service_debug(false);
            self.loaded = !self.engine.needs_loading()?;
        }
        if !self.loaded {
            self.loaded = self.engine.preload(window.clone())?;
            if self.loaded {
                // Build the first swapchain, pipelines and vendor temporal
                // context while the simulation clock is still stopped.
                let start = Instant::now();
                self.engine.advance(0.)?;
                // Both ping-pong buffers and the history-reading pipelines
                // must be ready before movement. The first Vulkan history
                // frame can otherwise block simulation for hundreds of ms.
                for _ in 0..2 {
                    window.pre_present_notify();
                    self.engine
                        .view(super::Output::Window {
                            handle: WindowHandle::new(window.clone())?,
                            dpi: window.scale_factor(),
                            extent: [size.width, size.height],
                            fps: None,
                        })
                        .context("warming the driving view")?;
                }
                if self.engine.profile_log.is_some() {
                    eprintln!(
                        "Driving view warmup {:.3} ms",
                        start.elapsed().as_secs_f64() * 1000.
                    );
                }
            }
            self.last_frame = Instant::now();
            return Ok(());
        }
        // Bound catch-up after a blocking window drag or system suspension.
        let dt = elapsed.as_secs_f64().min(0.25);
        self.engine.camera_motion(
            self.input.camera_motion(),
            std::mem::take(&mut self.mouse_delta),
            dt,
        )?;
        self.engine.begin_profile()?;
        // Keep input easing bounded separately. A one-second frame still
        // owes all 120 physics/plugin steps. Discard suspension time.
        self.engine.advance(elapsed.as_secs_f64().min(1.))?;
        if !elapsed.is_zero() {
            let rate = 1.0 / elapsed.as_secs_f64();
            self.fps = if self.fps == 0.0 {
                rate
            } else {
                self.fps * 0.9 + rate * 0.1
            };
        }
        window.pre_present_notify();
        let frame = self
            .engine
            .view(super::Output::Window {
                handle: WindowHandle::new(window.clone())?,
                dpi: window.scale_factor(),
                extent: [size.width, size.height],
                fps: Some(self.fps),
            })
            .context("presenting simulator frame")?;
        self.engine.timings = openbve_rhi::profile::finish();
        let t = self.engine.timings;
        if elapsed.as_millis() >= 150 && (t.frame < 10 || t.frame.is_multiple_of(8)) {
            let memory = self
                .engine
                .memory_report()
                .map_or_else(String::new, |m| format!(" {}", m.summary()));
            crate::debug::log(
                crate::debug::Level::Warn,
                "render",
                format!(
                    "slow frame {} elapsed={:.1}ms output={}x{} passes {:?} cpu_ms={:?} gpu_frame_ms={:?}{memory}",
                    t.frame,
                    elapsed.as_secs_f64() * 1000.,
                    size.width,
                    size.height,
                    openbve_rhi::profile::LABELS,
                    t.cpu,
                    t.gpu
                ),
            );
        }
        self.engine.record_frame(elapsed.as_secs_f64());
        self.camera = frame.camera;
        if let Some(log) = &mut self.frame_log {
            use std::io::Write;
            let (position, speed, waiting, presents) = self.engine.frame_stats()?;
            write!(
                log,
                "{},{},{:.3},{:.3},{:.3},{},{presents},{}",
                size.width,
                size.height,
                elapsed.as_secs_f64() * 1000.,
                position,
                speed,
                u8::from(waiting),
                self.engine.trial_rate().unwrap_or(1.)
            )?;
            let t = self.engine.timings;
            write!(log, ",{}", t.frame)?;
            for value in t.cpu {
                write!(log, ",{value:.4}")?;
            }
            if let Some((id, gpu)) = t.gpu {
                write!(log, ",{id}")?;
                for value in &gpu[openbve_rhi::profile::GPU_PASSES] {
                    write!(log, ",{value:.4}")?;
                }
            } else {
                write!(log, ",")?;
                for _ in openbve_rhi::profile::GPU_PASSES {
                    write!(log, ",")?;
                }
            }
            writeln!(log, ",{:.4},{:.4}", t.stream_cpu_ms, t.stream_gpu_ms)?;
            if let Some((end, speed, _)) = self.engine.benchmark
                && (position - end) * speed >= 0.
            {
                event_loop.exit();
            }
        }
        if self.engine.trial_finished() {
            event_loop.exit();
        }
        Ok(())
    }

    fn options_event(&mut self, event: &WindowEvent) -> Result<bool> {
        use winit::event::{MouseButton, MouseScrollDelta};
        let Some(cell) = &mut self.engine.ui.options else {
            return Ok(false);
        };
        let form = cell.get_mut();
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(w) = &self.window {
                    let scale = self
                        .ui_scale
                        .resolve(w.scale_factor())
                        .fit(w.inner_size().into(), [859, 661]);
                    let [x, y] = scale.pointer([position.x, position.y]);
                    form.move_to(x, y);
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if state.is_pressed() {
                    form.press();
                } else {
                    form.release();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => form.wheel(match delta {
                MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
            }),
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state.is_pressed()
                    && let PhysicalKey::Code(code) = event.physical_key
                {
                    form.key(
                        code,
                        event.text.as_deref().unwrap_or_default(),
                        super::modifier_bits(self.input.modifiers),
                    );
                }
            }
            WindowEvent::Focused(false) => {
                form.release();
                return Ok(false);
            }
            _ => return Ok(false),
        }
        if form.action.is_some() {
            self.engine.ui.options = None;
            return Ok(true);
        }
        if form.apply {
            let mut config = form.options.clone();
            let bindings = form.controls.clone();
            let applied = (|| -> Result<()> {
                crate::hardware::sanitize(&mut config, crate::hardware::current())?;
                self.engine.apply_live(config.clone())?;
                let root = crate::ui::settings();
                std::fs::create_dir_all(&root)?;
                config.save(&root.join("options.cfg"))?;
                if self.input.config.as_ref() != Some(&bindings) {
                    bindings.save(&root.join("Default.controls"))?;
                    self.engine.ui.commands = commands(&bindings);
                    self.input.config = Some(bindings);
                }
                self.input.disabled = config.get("controls", "useJoysticks") == Some("false");
                self.input.deadzone = config
                    .get("controls", "joystickAxisthreshold")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.);
                Ok(())
            })();
            if let Err(e) = applied {
                if let Some(cell) = &mut self.engine.ui.options {
                    cell.get_mut().failure(format!("{e:#}"));
                }
            } else {
                self.engine.ui.options = None;
                self.engine.ui.menu = crate::overlay::Menu::Hidden;
            }
            self.last_frame = Instant::now();
        }
        Ok(true)
    }
    fn handle(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) -> Result<()> {
        if self.options_event(&event)? {
            return Ok(());
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(false) => {
                if self.mouse_grab {
                    self.grab(false);
                }
                for command in self.input.release_all() {
                    self.execute(event_loop, command)?;
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.input.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        text,
                        state,
                        repeat,
                        ..
                    },
                is_synthetic: false,
                ..
            } => {
                use winit::keyboard::KeyCode::*;
                if self.loaded
                    && !self.engine.ui.console.disabled
                    && matches!(code, F12 | Backquote)
                    && self.input.modifiers.is_empty()
                    && self.engine.ui.menu != crate::overlay::Menu::Assign
                {
                    if state.is_pressed() && !repeat {
                        for cmd in self.input.release_all() {
                            self.execute(event_loop, cmd)?;
                        }
                        self.grab(false);
                        self.engine.ui.console.open = !self.engine.ui.console.open;
                    }
                    return Ok(());
                }
                if self.engine.ui.console.open {
                    if state.is_pressed()
                        && let Some(line) = self.engine.ui.console.key(code, text.as_deref())
                    {
                        self.engine.command(line);
                    }
                    return Ok(());
                }
                if state.is_pressed() {
                    if !self.loaded {
                        if code == Escape {
                            self.next = crate::Next::Menu(false);
                            event_loop.exit();
                        }
                        return Ok(());
                    }
                    use crate::overlay::Menu;
                    if self.engine.ui.menu == Menu::Assign {
                        if !repeat
                            && !matches!(
                                code,
                                ShiftLeft
                                    | ShiftRight
                                    | ControlLeft
                                    | ControlRight
                                    | AltLeft
                                    | AltRight
                            )
                        {
                            if code != Escape {
                                let input = openbve_formats::interface::ControlInput::Keyboard {
                                    key: super::key_name(code),
                                    modifiers: super::modifier_bits(self.input.modifiers),
                                };
                                let slot = self.engine.ui.selected.saturating_sub(2);
                                let commands = self
                                    .input
                                    .config
                                    .as_mut()
                                    .context("no control configuration")?;
                                if let Some(b) = commands.bindings.get_mut(slot) {
                                    b.input = input;
                                    self.save_controls()?;
                                }
                            }
                            self.engine.ui.menu = Menu::Controls;
                        }
                        return Ok(());
                    }
                }
                self.input.mode = Mode::from_ui(&self.engine.ui);
                self.input.view = Some((self.camera, self.engine.timetable_open()));
                if let Some(command) = self.input.keyboard(code, state.is_pressed(), repeat) {
                    self.execute(event_loop, command)?;
                }
            }
            WindowEvent::CursorMoved { position, .. }
                if self.engine.ui.menu != crate::overlay::Menu::Hidden
                    && !self.engine.ui.console.open =>
            {
                let cursor = [position.x, position.y];
                self.menu_pointer = Some(cursor);
                self.engine.ui.point_menu(cursor);
            }
            WindowEvent::CursorLeft { .. } => self.menu_pointer = None,
            WindowEvent::MouseInput {
                button: winit::event::MouseButton::Left,
                state: winit::event::ElementState::Pressed,
                ..
            } if self.engine.ui.menu != crate::overlay::Menu::Hidden
                && !self.engine.ui.console.open =>
            {
                if let Some(cursor) = self.menu_pointer
                    && self.engine.ui.point_menu(cursor)
                {
                    self.execute(event_loop, Command::Menu(winit::keyboard::KeyCode::Enter))?;
                }
            }
            WindowEvent::CursorMoved { position, .. } if self.engine.ui.switch_map.is_some() => {
                if let (Some(window), Some(map)) = (&self.window, &mut self.engine.ui.switch_map) {
                    let scale = self
                        .ui_scale
                        .resolve(window.scale_factor())
                        .fit(window.inner_size().into(), [400, 225]);
                    map.pointer = scale.pointer([position.x, position.y]);
                }
            }
            WindowEvent::MouseInput {
                button: winit::event::MouseButton::Left,
                state: winit::event::ElementState::Pressed,
                ..
            } if self.engine.ui.switch_map.is_some() => {
                if let Some(window) = &self.window {
                    let extent = window.inner_size().into();
                    let scale = self
                        .ui_scale
                        .resolve(window.scale_factor())
                        .fit(extent, [400, 225]);
                    self.engine.switch_click(scale.extent(extent), None);
                }
            }
            WindowEvent::MouseInput {
                button: winit::event::MouseButton::Right,
                state: winit::event::ElementState::Pressed,
                ..
            } if self.loaded && !self.engine.ui.console.open && !self.engine.ui.paused() => {
                self.grab(!self.mouse_grab);
                self.engine.ui.mouse_grab(self.mouse_grab);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let sign = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
                };
                if self.engine.ui.console.open {
                    self.engine.ui.console.scroll(sign * 3);
                    return Ok(());
                }
                if self.engine.ui.switch_map.is_some() {
                    self.engine.switch_click([0, 0], Some(sign > 0));
                    return Ok(());
                }
                if self.engine.ui.menu == crate::overlay::Menu::Assign {
                    return Ok(());
                }
                if self.engine.ui.menu != crate::overlay::Menu::Hidden {
                    self.engine.menu_key(if sign > 0 {
                        winit::keyboard::KeyCode::ArrowUp
                    } else {
                        winit::keyboard::KeyCode::ArrowDown
                    })?;
                } else if !self.engine.ui.paused() {
                    self.engine.input(crate::Action::Zoom(sign))?;
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop)?,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl ApplicationHandler for Simulator<'_> {
    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if self.mouse_grab
            && let winit::event::DeviceEvent::MouseMotion { delta } = event
        {
            self.mouse_delta[0] += delta.0;
            self.mouse_delta[1] += delta.1;
        }
    }
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let config = crate::ui::options().unwrap_or_default();
        let dimension = |key, default| {
            config
                .get("display", key)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(default)
                .clamp(300, 8192)
        };
        let native = event_loop
            .primary_monitor()
            .map(|m| m.size().to_logical::<u32>(m.scale_factor()))
            .unwrap_or(LogicalSize::new(960, 600));
        let auto = ["windowWidth", "windowHeight"]
            .iter()
            .all(|k| config.get("display", k).is_none_or(|v| v == "0"));
        let attributes = Window::default_attributes()
            .with_title(crate::MODERNBVE_VERSION_DISPLAY)
            .with_window_icon(crate::ui::window_icon().ok())
            .with_maximized(auto || config.get("display", "maximized") == Some("true"))
            .with_inner_size(LogicalSize::new(
                dimension("windowWidth", native.width),
                dimension("windowHeight", native.height),
            ))
            .with_min_inner_size(LogicalSize::new(540, 304));
        let attributes = if let Some((_, _, [w, h])) = self.engine.benchmark {
            attributes
                .with_maximized(false)
                .with_decorations(false)
                .with_active(false)
                .with_inner_size(winit::dpi::PhysicalSize::new(w, h))
        } else {
            attributes
        };
        match event_loop.create_window(attributes) {
            Ok(window) => {
                if config
                    .get("display", "mode")
                    .is_some_and(|s| s.eq_ignore_ascii_case("fullscreen"))
                {
                    window.set_fullscreen(Some(self.display_mode.resolve(&window)));
                }
                self.last_frame = Instant::now();
                window.request_redraw();
                self.window = Some(Arc::new(window));
            }
            Err(error) => {
                self.error = Some(anyhow::Error::new(error).context("creating simulator window"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if !event_loop.exiting()
            && let Err(error) = self.handle(event_loop, event)
        {
            self.error = Some(error);
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let delay = if !self.loaded {
            // Never stall foreground page loading on the FPS limiter or low-CPU timer.
            Duration::from_millis(2)
        } else if self.low_cpu {
            self.interval.max(Duration::from_millis(100))
        } else {
            self.interval
        };
        let next = self.last_frame + delay;
        if let Some(window) = &self.window
            && Instant::now() >= next
        {
            window.request_redraw();
            event_loop.set_control_flow(ControlFlow::Wait);
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }
}

fn commands(config: &openbve_formats::interface::Controls) -> Vec<String> {
    config
        .bindings
        .iter()
        .map(|b| {
            let key = match &b.input {
                openbve_formats::interface::ControlInput::Keyboard { key, modifiers } => format!(
                    "{}{}{}{}",
                    if modifiers & 2 != 0 { "Ctrl + " } else { "" },
                    if modifiers & 1 != 0 { "Shift + " } else { "" },
                    if modifiers & 4 != 0 { "Alt + " } else { "" },
                    key
                ),
                _ => format!("{:?}", b.input),
            };
            format!("{}    {}", b.command, key)
        })
        .collect()
}
pub(super) fn run(
    mut engine: Engine<'_>,
    events: &mut EventLoop<()>,
    names: [String; 2],
) -> Result<crate::Next> {
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
    let mut input = Bindings::default();
    let config = crate::ui::controls()?;
    engine.ui.commands = commands(&config);
    input.config = Some(config);
    input.single = engine.is_single();
    let preferences = crate::ui::options()?;
    input.disabled = preferences
        .get("controls", "useJoysticks")
        .is_some_and(|v| v.eq_ignore_ascii_case("false"));
    input.deadzone = preferences
        .get("controls", "joystickAxisthreshold")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.);
    let fps = preferences
        .get("quality", "fpslimit")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(120);
    engine.start_trial()?;
    let mut simulator = Simulator {
        ui_scale: crate::ui::ScaleChoice::read(&preferences),
        frame_log: if engine.profile_log.is_some()
            || preferences.get("quality", "frameLog") == Some("true")
        {
            use std::io::Write;
            let mut out = std::io::BufWriter::new(std::fs::File::create(
                engine
                    .profile_log
                    .clone()
                    .unwrap_or_else(|| crate::ui::settings().join("frames.csv")),
            )?);
            write!(
                out,
                "width,height,interval_ms,metres,kmh,waiting,vendor_presents,trial_rate,frame"
            )?;
            let labels = openbve_rhi::profile::LABELS;
            for name in labels {
                write!(out, ",cpu_{name}_ms")?;
            }
            write!(out, ",gpu_frame")?;
            for name in &labels[openbve_rhi::profile::GPU_PASSES] {
                write!(out, ",gpu_{name}_ms")?;
            }
            writeln!(out, ",worker_staging_ms,worker_gpu_upload_ms")?;
            Some(out)
        } else {
            None
        },
        display_mode: DisplayMode::read(&preferences),
        low_cpu: false,
        interval: Duration::from_secs_f64(1. / f64::from(fps.min(1000))),
        engine,
        window: None,
        error: None,
        input,
        loaded: false,
        next: crate::Next::Exit,
        camera: Camera::Cab,
        menu_pointer: None,
        mouse_grab: false,
        mouse_delta: [0.; 2],
        last_frame: Instant::now(),
        fps: 0.0,
    };
    events
        .run_app_on_demand(&mut simulator)
        .context("running simulator event loop")?;
    match simulator.error {
        Some(error) => Err(error),
        None => {
            if simulator.loaded && simulator.engine.benchmark.is_none() {
                simulator.engine.review(&names)?;
            }
            Ok(simulator.next)
        }
    }
}
