use super::input::{Bindings, Command};
use crate::{Camera, Engine};
use anyhow::{Context, Result};
use openbve_rhi::{WindowHandle, desktop::controller_state};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{KeyEvent, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::PhysicalKey,
    window::{Window, WindowId},
};

struct Simulator<'a> {
    interval: Duration,
    low_cpu: bool,
    engine: Engine<'a>,
    window: Option<Arc<Window>>,
    error: Option<anyhow::Error>,
    input: Bindings,
    camera: Camera,
    hud: bool,
    loaded: bool,
    next: crate::Next,
    last_frame: Instant,
    fps: f64,
}

impl Simulator<'_> {
    fn execute(&mut self, event_loop: &ActiveEventLoop, command: Command) -> Result<()> {
        match command {
            Command::Drive(action) => self.engine.input(action)?,
            Command::ToggleHud => self.hud = !self.hud,
            Command::Menu(key) => {
                if let Some(next) = self.engine.menu_key(key)? {
                    self.next = next;
                    event_loop.exit();
                }
            }
            Command::Fullscreen => {
                if let Some(window) = &self.window {
                    window.set_fullscreen(
                        window
                            .fullscreen()
                            .is_none()
                            .then_some(winit::window::Fullscreen::Borderless(None)),
                    );
                }
            }
            Command::Clock => self.engine.ui.hide_clock ^= true,
            Command::Speed => self.engine.ui.speed = (self.engine.ui.speed + 1) % 3,
            Command::Gradient => self.engine.ui.gradient = (self.engine.ui.gradient + 1) % 4,
            Command::Distance => self.engine.ui.distance = (self.engine.ui.distance + 1) % 3,
            Command::Fast => self.engine.ui.fast ^= true,
            Command::CpuMode => self.low_cpu ^= true,
            Command::Quit => event_loop.exit(),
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
            && !self.engine.ui.paused()
            && self.window.as_ref().is_some_and(|w| w.has_focus())
        {
            let (buttons, axes) = controller_state().unwrap_or((0, [f32::NAN; 6]));
            for command in self.input.sample(buttons, axes, self.camera) {
                self.execute(event_loop, command)?;
            }
        }

        let Some(window) = &self.window else {
            return Ok(());
        };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        if !self.loaded {
            self.loaded = self.engine.preload(window.clone())?;
            self.last_frame = Instant::now();
            return Ok(());
        }
        // Bound catch-up after a blocking window drag or system suspension.
        self.engine.advance(elapsed.as_secs_f64().min(0.25))?;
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
                fps: self.hud.then_some(self.fps),
            })
            .context("presenting simulator frame")?;
        self.camera = frame.camera;
        Ok(())
    }

    fn handle(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) -> Result<()> {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(false) => {
                for command in self.input.release_all() {
                    self.execute(event_loop, command)?;
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => self.input.modifiers = modifiers.state(),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        state,
                        repeat,
                        ..
                    },
                is_synthetic: false,
                ..
            } => {
                use winit::keyboard::KeyCode::*;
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
                    if matches!(code, Enter | NumpadEnter)
                        && self.engine.ui.menu == Menu::Reset
                        && self.engine.ui.selected == 1
                    {
                        self.input.config = Some(openbve_formats::interface::Controls::read(
                            &crate::ui::asset().join("Controls/Default.controls"),
                        )?);
                        self.save_controls()?;
                        self.engine.ui.menu = Menu::Controls;
                        self.engine.ui.selected = 0;
                        return Ok(());
                    }
                    if matches!(code, Escape | Pause | F9)
                        || self.engine.ui.menu != crate::overlay::Menu::Hidden
                    {
                        if repeat && !matches!(code, ArrowUp | ArrowDown | PageUp | PageDown) {
                            return Ok(());
                        }
                        let jumping = self.engine.ui.menu == Menu::Jump
                            && self.engine.ui.selected != 0
                            && matches!(code, Enter | NumpadEnter);
                        if let Some(next) = self.engine.menu_key(code)? {
                            self.next = next;
                            event_loop.exit();
                        } else if jumping {
                            self.loaded = false;
                        }
                        return Ok(());
                    }
                    let ctrl = self.input.modifiers.control_key();
                    match code {
                        F3 if self.camera == Camera::Cab && !ctrl && !repeat => {
                            self.engine.input(crate::Action::ToggleTimetable)?;
                            return Ok(());
                        }
                        F3 if !repeat => {
                            self.engine.input(crate::Action::FlyBy)?;
                            return Ok(());
                        }
                        F4 | ArrowDown | ArrowUp
                            if self.engine.timetable_open() && (code == F4 || ctrl) =>
                        {
                            let step = if code == ArrowUp || self.input.modifiers.shift_key() {
                                -46
                            } else {
                                46
                            };
                            self.engine.ui.scroll = (self.engine.ui.scroll + step).max(0);
                            return Ok(());
                        }
                        F4 if !repeat => {
                            self.engine.input(crate::Action::PointOfInterest)?;
                            return Ok(());
                        }
                        PageUp | PageDown if self.camera != Camera::Cab => {
                            self.engine.input(crate::Action::Car(if code == PageUp {
                                -1
                            } else {
                                1
                            }))?;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
                if let Some(command) = self.input.keyboard(code, state.is_pressed(), repeat) {
                    self.execute(event_loop, command)?;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let sign = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y.signum() as i32,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y.signum() as i32,
                };
                if self.engine.ui.menu != crate::overlay::Menu::Hidden {
                    self.engine.menu_key(if sign > 0 {
                        winit::keyboard::KeyCode::ArrowUp
                    } else {
                        winit::keyboard::KeyCode::ArrowDown
                    })?;
                } else {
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
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let config = crate::ui::options().unwrap_or_default();
        let dimension = |key, default| {
            config
                .get("display", key)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(default)
                .clamp(300, 8192)
        };
        let attributes = Window::default_attributes()
            .with_fullscreen(
                (config.get("display", "mode") == Some("fullscreen"))
                    .then_some(winit::window::Fullscreen::Borderless(None)),
            )
            .with_title(crate::MODERNBVE_VERSION_DISPLAY)
            .with_window_icon(crate::ui::window_icon().ok())
            .with_inner_size(LogicalSize::new(
                dimension("windowWidth", 960),
                dimension("windowHeight", 600),
            ))
            .with_min_inner_size(LogicalSize::new(540, 304));
        match event_loop.create_window(attributes) {
            Ok(window) => {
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
        let next = self.last_frame
            + if self.low_cpu {
                self.interval.max(Duration::from_millis(100))
            } else {
                self.interval
            };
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
    let mut simulator = Simulator {
        low_cpu: false,
        interval: Duration::from_secs_f64(1. / f64::from(fps.min(1000))),
        engine,
        window: None,
        error: None,
        input,
        loaded: false,
        next: crate::Next::Exit,
        camera: Camera::Cab,
        hud: false,
        last_frame: Instant::now(),
        fps: 0.0,
    };
    events
        .run_app_on_demand(&mut simulator)
        .context("running simulator event loop")?;
    match simulator.error {
        Some(error) => Err(error),
        None => {
            if simulator.loaded {
                simulator.engine.review(&names)?;
            }
            Ok(simulator.next)
        }
    }
}
