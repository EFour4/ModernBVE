//! Keyboard defaults from assets/Controls/Default.controls. Keep security
//! switches latched until release, as in ProcessControls.Digital.cs.

use crate::engine::camera::Motion;
use crate::{Action, Camera};
use openbve_plugin_host::Horn;
use winit::keyboard::{KeyCode, ModifiersState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Drive(Action),
    ToggleHud,
    Fps,
    Ats,
    Backface,
    RouteInfo,
    SwitchMenu,
    Quit,
    Fullscreen,
    Clock,
    Speed,
    Gradient,
    Distance,
    Fast,
    CpuMode,
    Menu(KeyCode),
}

use Command::{Drive, Quit, ToggleHud};

// OpenBveApi/Runtime/System/VirtualKeys.cs, S through L.
const SECURITY: [&str; 20] = [
    "S", "A1", "A2", "B1", "B2", "C1", "C2", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N",
    "O", "P",
];

fn bound(
    binding: &openbve_formats::interface::Binding,
    single: bool,
    repeat: bool,
) -> Option<Command> {
    let action = match binding.command.as_str() {
        "POWER_ANY_NOTCH" => Action::PowerNotch(binding.option),
        "BRAKE_ANY_NOTCH" => Action::BrakeNotch(binding.option),
        "REVERSER_ANY_POSITION" => Action::ReverserPosition(binding.option),
        name => return digital(name, single, repeat),
    };
    (!repeat).then_some(Drive(action))
}

fn digital(name: &str, single: bool, repeat: bool) -> Option<Command> {
    Some(match name {
        "POWER_INCREASE" if !single => Drive(Action::PowerUp),
        "POWER_DECREASE" if !single => Drive(Action::PowerDown),
        "BRAKE_DECREASE" => Drive(Action::BrakeDown),
        "BRAKE_INCREASE" => Drive(Action::BrakeUp),
        "LOCOBRAKE_INCREASE" => Drive(Action::LocoBrake(1)),
        "LOCOBRAKE_DECREASE" => Drive(Action::LocoBrake(-1)),
        "SINGLE_POWER" if single => Drive(Action::PowerUp),
        "SINGLE_NEUTRAL" if single => Drive(Action::Neutral),
        "SINGLE_BRAKE" if single => Drive(Action::BrakeUp),
        "CAMERA_ROTATE_LEFT" => Drive(Action::Pan(-1, 0)),
        "CAMERA_ROTATE_RIGHT" => Drive(Action::Pan(1, 0)),
        "CAMERA_ROTATE_UP" => Drive(Action::Pan(0, -1)),
        "CAMERA_ROTATE_DOWN" => Drive(Action::Pan(0, 1)),
        "CAMERA_ZOOM_IN" => Drive(Action::Zoom(1)),
        "CAMERA_ZOOM_OUT" => Drive(Action::Zoom(-1)),
        "CAMERA_MOVE_FORWARD" => Drive(Action::Move([0, 0, 1])),
        "CAMERA_MOVE_BACKWARD" => Drive(Action::Move([0, 0, -1])),
        "CAMERA_MOVE_LEFT" => Drive(Action::Move([-1, 0, 0])),
        "CAMERA_MOVE_RIGHT" => Drive(Action::Move([1, 0, 0])),
        "CAMERA_MOVE_UP" => Drive(Action::Move([0, 1, 0])),
        "CAMERA_MOVE_DOWN" => Drive(Action::Move([0, -1, 0])),
        "CAMERA_ROTATE_CW" => Drive(Action::Roll(-1)),
        "CAMERA_ROTATE_CCW" => Drive(Action::Roll(1)),
        "TIMETABLE_UP" => Drive(Action::Scroll(-46)),
        "TIMETABLE_DOWN" => Drive(Action::Scroll(46)),
        _ if repeat => return None,
        "HOLD_BRAKE" | "BRAKE_HOLD" => Drive(Action::HoldBrake),
        "CYLINDER_COCKS" => Drive(Action::CylinderCocks),
        "PLAY_MIC_SOUNDS" => Drive(Action::PlayMicSounds),
        "UNCOUPLE_FRONT" => Drive(Action::Uncouple(openbve_sim::CouplerEnd::Front)),
        "UNCOUPLE_REAR" => Drive(Action::Uncouple(openbve_sim::CouplerEnd::Rear)),
        "SWITCH_MENU" => Command::SwitchMenu,
        "BRAKE_EMERGENCY" | "SINGLE_EMERGENCY" => Drive(Action::Emergency),
        "REVERSER_FORWARD" => Drive(Action::Forward),
        "REVERSER_BACKWARD" => Drive(Action::Backward),
        "CAMERA_RESET" => Drive(Action::ResetCamera),
        "CAMERA_HEADOUT_LEFT" => Drive(Action::HeadOut(-1)),
        "CAMERA_HEADOUT_RIGHT" => Drive(Action::HeadOut(1)),
        "CAMERA_RESTRICTION" => Drive(Action::CameraRestriction),
        "ACCESS_PERMISSIVE_SECTION" => Drive(Action::ContactSignaller),
        "ACCESSIBILITY_CURRENT_SPEED" => Drive(Action::ReadSpeed),
        "ACCESSIBILITY_NEXT_SIGNAL" => Drive(Action::ReadSignal),
        "ACCESSIBILITY_NEXT_STATION" => Drive(Action::ReadStation),
        "ACCESSIBILITY_NEXT_LIMIT" => Drive(Action::ReadLimit),
        "MISC_CPUMODE" => Command::CpuMode,
        "SHOW_EVENTS" => Drive(Action::ShowEvents),
        "CAMERA_INTERIOR" => Drive(Action::Camera(Camera::Cab)),
        "CAMERA_INTERIOR_NOPANEL" => Drive(Action::CabNoPanel),
        "CAMERA_EXTERIOR" => Drive(Action::Camera(Camera::Exterior)),
        "CAMERA_TRACK" => Drive(Action::Camera(Camera::Track)),
        "CAMERA_FLYBY" => Drive(Action::FlyBy),
        "CAMERA_POI_NEXT" => Drive(Action::PointOfInterest),
        "DOORS_LEFT" => Drive(Action::LeftDoors),
        "DOORS_RIGHT" => Drive(Action::RightDoors),
        "MISC_AI" => Drive(Action::ToggleAi),
        "MISC_MUTE" => Drive(Action::ToggleMute),
        "DEVICE_CONSTSPEED" => Drive(Action::ToggleConstantSpeed),
        "HEADLIGHT_TOGGLE" => Drive(Action::HeadlightToggle),
        "HEADLIGHT_BEAM" => Drive(Action::HeadlightBeam),
        "TIMETABLE_TOGGLE" => Drive(Action::ToggleTimetable),
        "MISC_INTERFACE" => ToggleHud,
        "MISC_FULLSCREEN" => Command::Fullscreen,
        "MISC_FPS" => Command::Fps,
        "DEBUG_ATS" => Command::Ats,
        "MISC_BACKFACE" => Command::Backface,
        "MISC_CLOCK" => Command::Clock,
        "MISC_SPEED" => Command::Speed,
        "MISC_GRADIENT" => Command::Gradient,
        "MISC_DIST_NEXT_STATION" => Command::Distance,
        "MISC_TIMEFACTOR" => Command::Fast,
        "MISC_PAUSE" => Command::Menu(KeyCode::Pause),
        "MENU_ACTIVATE" | "MENU_BACK" => Command::Menu(KeyCode::Escape),
        "MENU_UP" => Command::Menu(KeyCode::ArrowUp),
        "MENU_DOWN" => Command::Menu(KeyCode::ArrowDown),
        "MENU_ENTER" => Command::Menu(KeyCode::Enter),
        "ROUTE_INFORMATION" => Command::RouteInfo,
        "CAMERA_POI_PREVIOUS" => Drive(Action::PreviousPoint),
        "MISC_QUIT" => Quit,
        _ => return None,
    })
}
// Translations.SecurityToVirtualKey and OpenBveApi/Runtime/System/VirtualKeys.cs
// The three horn latches follow the ATS keys in the local pressed bitset.
// They generate HornBlow and Stop, never out-of-range plugin key events.
const PRIMARY: usize = 39;
const SECONDARY: usize = 40;
const MUSIC: usize = 41;
// This is a local safety-device latch, outside the legacy ATS virtual key range.
const SUPERVISION: usize = 42;
fn latch(name: &str) -> Option<usize> {
    if let Some(k) = name.strip_prefix("SECURITY_") {
        return SECURITY.iter().position(|&s| s == k);
    }
    [
        "WIPER_SPEED_UP",
        "WIPER_SPEED_DOWN",
        "FILL_FUEL",
        "LIVE_STEAM_INJECTOR",
        "EXHAUST_STEAM_INJECTOR",
        "INCREASE_CUTOFF",
        "DECREASE_CUTOFF",
        "BLOWERS",
        "ENGINE_START",
        "ENGINE_STOP",
        "GEAR_UP",
        "GEAR_DOWN",
        "RAISE_PANTOGRAPH",
        "LOWER_PANTOGRAPH",
        "MAIN_BREAKER",
        "DOORS_LEFT",
        "DOORS_RIGHT",
        "SANDERS",
        "HEADLIGHTS",
        "HORN_PRIMARY",
        "HORN_SECONDARY",
        "HORN_MUSIC",
        "DRIVER_SUPERVISION",
    ]
    .iter()
    .position(|&s| s == name)
    .map(|i| 20 + i)
}

// OpenBVE/System/Input/ProcessControls.cs:149–203. Route shared bindings
// (e.g. Enter for menu selection and horn) before mutating held key state.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Driving,
    Paused,
    SwitchMap,
    Menu,
}
impl Mode {
    pub fn from_ui(ui: &crate::overlay::State) -> Self {
        if ui.switch_map.is_some() {
            Self::SwitchMap
        } else if ui.menu != crate::overlay::Menu::Hidden {
            Self::Menu
        } else if ui.pause {
            Self::Paused
        } else {
            Self::Driving
        }
    }
    fn allows(self, command: Command) -> bool {
        use KeyCode::*;
        match self {
            Self::Driving => !matches!(command, Command::Menu(ArrowUp | ArrowDown | Enter)),
            Self::Paused => matches!(
                command,
                Command::Menu(Pause | Escape | F9)
                    | Command::RouteInfo
                    | Command::SwitchMenu
                    | Command::Fullscreen
                    | Quit
                    | Drive(Action::ToggleMute)
            ),
            Self::Menu => matches!(command, Command::Menu(key) if key != Pause),
            Self::SwitchMap => matches!(command, Command::SwitchMenu | Command::Menu(Escape)),
        }
    }
}

#[derive(Default)]
pub(super) struct Bindings {
    pub modifiers: ModifiersState,
    pub single: bool,
    pub config: Option<openbve_formats::interface::Controls>,
    pressed: std::collections::HashSet<KeyCode>,
    held: std::collections::HashMap<KeyCode, usize>,
    handle_keys: std::collections::HashMap<KeyCode, bool>,
    camera_keys: std::collections::HashMap<KeyCode, Action>,
    camera_pad: Motion,
    keys: u64,
    pad_keys: u64,
    blocked: u64,
    pub mode: Mode,
    pub view: Option<(Camera, bool)>,
    pub deadzone: f32,
    pub disabled: bool,
    active: Vec<usize>,
    buttons: u16,
}

const PAD_ACK: u16 = 0x1000;

fn virtual_down(index: usize) -> Command {
    match index {
        35 => Drive(Action::LeftDoors),
        36 => Drive(Action::RightDoors),
        20 => Drive(Action::Wiper(1)),
        21 => Drive(Action::Wiper(-1)),
        PRIMARY => Drive(Action::Horn),
        SECONDARY => Drive(Action::OtherHorn(Horn::Secondary)),
        MUSIC => Drive(Action::OtherHorn(Horn::Music)),
        SUPERVISION => Drive(Action::DriverSupervision(true)),
        _ => Drive(Action::Key(index as i32, true)),
    }
}
fn release(index: usize) -> Command {
    Drive(match index {
        PRIMARY => Action::ReleaseHorn(Horn::Primary),
        SECONDARY => Action::ReleaseHorn(Horn::Secondary),
        MUSIC => Action::ReleaseHorn(Horn::Music),
        SUPERVISION => Action::DriverSupervision(false),
        _ => Action::Key(index as i32, false),
    })
}
impl Bindings {
    pub fn camera_motion(&self) -> Motion {
        let mut motion = self.camera_pad;
        for &action in self.camera_keys.values() {
            motion.include(action, 1.);
        }
        motion
    }
    pub fn stop_camera(&mut self) {
        self.camera_keys.clear();
        self.camera_pad = Motion::default();
    }
    fn update_latches(&mut self, keys: u64, driving: bool) {
        // Keep sending existing releases. A button first pressed in a
        // menu must be released before it can operate the train.
        self.blocked &= keys;
        if !driving {
            self.blocked |= keys & !self.pad_keys;
        }
        self.pad_keys = keys & !self.blocked;
    }
    #[cfg(test)]
    fn sample(&mut self, buttons: u16, axes: [f32; 6], camera: Camera) -> Vec<Command> {
        self.sample_devices(&[Some((buttons, axes))], camera)
    }
    pub fn sample_devices(
        &mut self,
        pads: &[Option<(u16, [f32; 6])>],
        camera: Camera,
    ) -> Vec<Command> {
        use openbve_formats::interface::ControlInput;
        self.camera_pad = Motion::default();
        if self.disabled {
            return Vec::new();
        }
        let previous = self.security();
        let mut active = Vec::new();
        let mut mapped = false;
        let mut keys = 0u64;
        let mut events = Vec::new();
        for (row, binding) in self.config.iter().flat_map(|c| &c.bindings).enumerate() {
            let ControlInput::Joystick {
                device,
                component,
                element,
                direction,
            } = &binding.input
            else {
                continue;
            };
            let slot = if device.eq_ignore_ascii_case("xinput") {
                0
            } else if let Ok(slot) = device.parse::<usize>() {
                slot
            } else {
                continue;
            };
            let (buttons, axes) = pads
                .get(slot)
                .copied()
                .flatten()
                .unwrap_or((0, [f32::NAN; 6]));
            let Ok(n) = usize::try_from(*element) else {
                continue;
            };
            mapped = true;
            // ProcessControls.Analog.cs. Full axes use [-1,1], while
            // half axes measure only motion in the configured direction.
            if self.mode == Mode::Driving
                && component == "axis"
                && let Some(&value) = axes.get(n)
                && value.is_finite()
            {
                let threshold = self.deadzone.clamp(0., 0.99);
                let directed = value * direction.signum() as f32;
                let v = directed.signum()
                    * ((directed.abs() - threshold) / (1. - threshold)).clamp(0., 1.);
                let scaler = |x: f32| (x * 32767.).round_ties_even() as i16;
                if let Some(Drive(action)) = bound(binding, self.single, false)
                    && self.camera_pad.include(action, f64::from(v.max(0.)))
                {
                    continue;
                }
                let action = match binding.command.as_str() {
                    "POWER_FULLAXIS" if !self.single => {
                        Some(Action::PowerAxis(scaler((v + 1.) * 0.5)))
                    }
                    "POWER_HALFAXIS" if !self.single => Some(Action::PowerAxis(scaler(v.max(0.)))),
                    "BRAKE_FULLAXIS" if !self.single => {
                        Some(Action::BrakeAxis(scaler((v + 1.) * 0.5)))
                    }
                    "BRAKE_HALFAXIS" if !self.single => Some(Action::BrakeAxis(scaler(v.max(0.)))),
                    "SINGLE_FULLAXIS" if self.single => Some(Action::SingleAxis(scaler(v))),
                    "REVERSER_FULLAXIS" => Some(Action::ReverserAxis(v.round_ties_even() as i8)),
                    _ => None,
                };
                if let Some(action) = action {
                    events.push(Drive(action));
                    continue;
                }
            }
            let down = match component.as_str() {
                // XInput A, B, X, Y, shoulders, back, start, stick clicks
                "button" => super::PAD_BUTTONS
                    .get(n)
                    .is_some_and(|mask| buttons & mask != 0),
                "axis" => axes
                    .get(n)
                    .is_some_and(|v| *v * direction.signum() as f32 > self.deadzone.max(0.5)),
                // OpenTK hats start at up and rotate clockwise, with centered=0
                "hat" if n == 0 => super::PAD_HAT
                    .get(*direction as usize)
                    .is_some_and(|&hat| hat != 0 && buttons & 15 == hat),
                _ => false,
            };
            if !down {
                if self.mode == Mode::Driving
                    && self.active.contains(&row)
                    && let Some(power) = supervision_handle(&binding.command)
                {
                    events.push(Drive(Action::HandleReleased { power }));
                }
                continue;
            }
            active.push(row);
            if self.mode == Mode::Driving
                && let Some(Drive(action)) = bound(binding, self.single, false)
                && self.camera_pad.include(action, 1.)
            {
                continue;
            }
            if let Some(k) = latch(&binding.command) {
                keys |= 1 << k;
            } else if !self.active.contains(&row)
                && let Some(cmd) = bound(binding, self.single, false)
                && self.mode.allows(cmd)
            {
                events.push(cmd);
            }
        }
        if !mapped {
            let buttons = pads.first().copied().flatten().unwrap_or_default().0;
            return self.gamepad(buttons, camera).collect();
        }
        self.active = active;
        // One UI transition per sample, including a shared pause/button
        // assignment. Continue delivering releases from the previous frame.
        let menu = events
            .iter()
            .copied()
            .find(|c| matches!(c, Command::Menu(_)));
        if let Some(command) = menu {
            events.clear();
            events.push(command);
        }
        self.update_latches(keys, self.mode == Mode::Driving && menu.is_none());
        let current = self.security();
        for k in 0..=SUPERVISION {
            if (previous ^ current) & (1 << k) != 0 {
                events.push(if current & (1 << k) != 0 {
                    virtual_down(k)
                } else {
                    release(k)
                });
            }
        }
        events
    }
    fn security(&self) -> u64 {
        self.keys | self.pad_keys
    }

    pub fn keyboard(&mut self, code: KeyCode, down: bool, repeat: bool) -> Option<Command> {
        use openbve_formats::interface::ControlInput;
        if !down {
            self.pressed.remove(&code);
            self.camera_keys.remove(&code);
            if let Some(power) = self.handle_keys.remove(&code) {
                return Some(Drive(Action::HandleReleased { power }));
            }
            let index = self.held.remove(&code)?;
            let prev = self.security();
            if !self.held.values().any(|&i| i == index) {
                self.keys &= !(1 << index);
            }
            return (self.security() != prev).then_some(release(index));
        }
        let first_press = self.pressed.insert(code);
        // Windows tracks WM_KEYDOWN KF_REPEAT per Virtual Key rather than per
        // physical scancode. With NumLock off, holding ArrowLeft/Right/Up/Down
        // makes Numpad4/6/8/2 (and vice versa) arrive with repeat=true because
        // both map to VK_LEFT/VK_RIGHT/VK_UP/VK_DOWN.
        let repeat = repeat
            && !(first_press
                && self
                    .pressed
                    .iter()
                    .any(|&other| other != code && shares_virtual_key(code, other)));
        if self.config.is_none() {
            // Runtime passes the user configuration at window creation.
            // Standalone input tests always start from the shipped defaults.
            let mut loaded = openbve_formats::interface::Controls::read(
                &crate::ui::asset().join("Controls/Default.controls"),
            )
            .ok();
            if let Some(cfg) = loaded.as_mut() {
                crate::ui::ensure_modern_control_defaults(cfg);
            }
            self.config = loaded;
        }
        let name = super::key_name(code);
        let mods = super::modifier_bits(self.modifiers);
        let mut assigned = false;
        for b in &self.config.as_ref()?.bindings {
            let ControlInput::Keyboard { key, modifiers } = &b.input else {
                continue;
            };
            if *modifiers != mods || !name.eq_ignore_ascii_case(key) {
                continue;
            }
            assigned = true;
            // Default.controls assigns RouteInformation twice. Retain the
            // ModernBVE F9 load log alongside the upstream F8 cycling map.
            if code == KeyCode::F9 && mods == 0 && b.command == "ROUTE_INFORMATION" && !repeat {
                return Some(Command::Menu(KeyCode::F9));
            }
            if self.mode == Mode::Driving
                && let Some((camera, _)) = self.view
            {
                // Preserve the contextual shortcuts only for the default assignments.
                use KeyCode::*;
                match (code, mods, b.command.as_str()) {
                    (PageUp, 0, "SECURITY_C1") if camera == Camera::Exterior => {
                        return Some(Drive(Action::Car(-1)));
                    }
                    (PageDown, 0, "SECURITY_C2") if camera == Camera::Exterior => {
                        return Some(Drive(Action::Car(1)));
                    }
                    _ => {}
                }
            }
            if let Some(index) = latch(&b.command) {
                if self.mode != Mode::Driving {
                    continue;
                }
                if repeat {
                    return None;
                }

                let prev = self.security();
                self.keys |= 1 << index;
                self.held.insert(code, index);
                return (prev != self.security()).then_some(virtual_down(index));
            }
            if let Some(cmd) = bound(b, self.single, repeat)
                && self.mode.allows(cmd)
            {
                if let Some(power) = supervision_handle(&b.command) {
                    self.handle_keys.insert(code, power);
                }
                if let Drive(
                    action
                    @ (Action::Move(_) | Action::Roll(_) | Action::Pan(..) | Action::Zoom(_)),
                ) = cmd
                {
                    // Idempotent insert: keep simultaneous camera keys active
                    // even if the OS marks a shared-VK press as a repeat.
                    self.camera_keys.insert(code, action);
                    return None;
                }
                return Some(cmd);
            }
        }
        use KeyCode::*;
        // A partial controller-only profile must leave a way into the menu.
        if !assigned && code == Escape && !repeat {
            return Some(Command::Menu(Escape));
        }
        if self.mode == Mode::Menu
            && (matches!(code, ArrowUp | ArrowDown | PageUp | PageDown)
                || !repeat && matches!(code, Enter | NumpadEnter | Escape | F9))
        {
            return Some(Command::Menu(code));
        }
        if self.mode == Mode::Driving && !assigned {
            match (code, mods, self.view) {
                // The console reserves unmodified F12. Keep CPU mode
                // available without displacing an explicit user binding.
                (F12, 2, _) if !repeat => return Some(Command::CpuMode),
                (F3, 2, Some(_)) if !repeat => return Some(Drive(Action::FlyBy)),
                (F4, 1, Some((_, true))) => return Some(Drive(Action::Scroll(-46))),
                (KeyL, 1, _) if !repeat => return Some(Drive(Action::HeadlightToggle)),
                (KeyK, 1, _) if !repeat => return Some(Drive(Action::HeadlightBeam)),
                _ => {}
            }
        }
        None
    }

    pub fn gamepad(&mut self, state: u16, camera: Camera) -> impl Iterator<Item = Command> + use<> {
        let previous = self.security();
        let pressed = state & !self.buttons;
        self.buttons = state;
        self.update_latches(
            u64::from(state & PAD_ACK != 0)
                | (u64::from((state >> 6) & 3) << 35)
                | (u64::from(state & 0x4000 != 0) << PRIMARY),
            self.mode == Mode::Driving,
        );
        let next = match camera {
            Camera::Cab => Camera::Exterior,
            Camera::Exterior => Camera::Track,
            Camera::Track => Camera::Cab,
        };
        // XINPUT_GAMEPAD.wButtons. One notch per press, including on slow frames.
        let switches = [
            (0x0001, Drive(Action::PowerUp)),
            (0x0002, Drive(Action::PowerDown)),
            (0x0004, Drive(Action::Backward)),
            (0x0008, Drive(Action::Forward)),
            (0x0010, Drive(Action::ToggleAi)),
            (0x0020, ToggleHud),
            (0x0100, Drive(Action::BrakeDown)),
            (0x0200, Drive(Action::BrakeUp)),
            (0x2000, Drive(Action::Emergency)),
            (0x8000, Drive(Action::Camera(next))),
        ];
        // Keep the default driving layout, but let an unconfigured pad
        // operate an already open menu without triggering ATS or notches.
        let navigation = match self.mode {
            Mode::Driving => None,
            Mode::Paused if pressed & 0x0010 != 0 => Some(KeyCode::Pause),
            Mode::Paused if pressed & 0x0020 != 0 => Some(KeyCode::Escape),
            Mode::Menu if pressed & 0x2020 != 0 => Some(KeyCode::Escape),
            Mode::Menu if pressed & 0x1000 != 0 => Some(KeyCode::Enter),
            Mode::Menu if pressed & 1 != 0 => Some(KeyCode::ArrowUp),
            Mode::Menu if pressed & 2 != 0 => Some(KeyCode::ArrowDown),
            _ => None,
        };
        let current = self.security();
        let transitions = (0..=SUPERVISION).filter_map(move |k| {
            if (previous ^ current) & (1 << k) == 0 {
                return None;
            }
            Some(if current & (1 << k) != 0 {
                virtual_down(k)
            } else {
                release(k)
            })
        });
        let mode = self.mode;
        switches
            .into_iter()
            .filter_map(move |(mask, command)| {
                (pressed & mask != 0 && mode.allows(command)).then_some(command)
            })
            .chain(navigation.map(Command::Menu))
            .chain(transitions)
    }

    pub fn release_all(&mut self) -> impl Iterator<Item = Command> + use<> {
        self.stop_camera();
        let previous = self.security();
        self.keys = 0;
        self.buttons = 0;
        self.pad_keys = 0;
        self.blocked = 0;
        self.active.clear();
        self.modifiers = ModifiersState::empty();
        self.pressed.clear();
        self.held.clear();
        self.handle_keys.clear();
        (0..=SUPERVISION)
            .filter_map(move |index| (previous & (1 << index) != 0).then_some(release(index)))
    }
}

fn shares_virtual_key(a: KeyCode, b: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        (a, b),
        (ArrowLeft, Numpad4)
            | (Numpad4, ArrowLeft)
            | (ArrowRight, Numpad6)
            | (Numpad6, ArrowRight)
            | (ArrowUp, Numpad8)
            | (Numpad8, ArrowUp)
            | (ArrowDown, Numpad2)
            | (Numpad2, ArrowDown)
            | (PageUp, Numpad9)
            | (Numpad9, PageUp)
            | (PageDown, Numpad3)
            | (Numpad3, PageDown)
            | (Home, Numpad7)
            | (Numpad7, Home)
            | (End, Numpad1)
            | (Numpad1, End)
            | (Insert, Numpad0)
            | (Numpad0, Insert)
            | (Delete, NumpadDecimal)
            | (NumpadDecimal, Delete)
            | (Enter, NumpadEnter)
            | (NumpadEnter, Enter)
    )
}

fn supervision_handle(name: &str) -> Option<bool> {
    match name {
        "POWER_INCREASE" | "POWER_DECREASE" => Some(true),
        "BRAKE_INCREASE" | "BRAKE_DECREASE" | "BRAKE_EMERGENCY" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;

    #[test]
    fn no_panel_hides_player_cab_until_another_view_is_selected() -> anyhow::Result<()> {
        let mut input = Bindings {
            config: Some(openbve_formats::interface::Controls::parse(
                "CAMERA_INTERIOR_NOPANEL, keyboard, F3, 0\nCAMERA_INTERIOR, keyboard, F1, 0",
            )?),
            ..Default::default()
        };
        let mut ui = crate::overlay::State::default();
        for (code, hidden) in [(F3, true), (F1, false)] {
            let Some(Drive(action)) = input.keyboard(code, true, false) else {
                anyhow::bail!("missing cab binding")
            };
            assert_eq!(ui.resolve_panel(action), Action::Camera(Camera::Cab));
            assert_eq!(ui.hide_cab, hidden);
            ui.resolve_panel(Action::BrakeUp);
            assert_eq!(ui.hide_cab, hidden);
        }
        Ok(())
    }
    #[test]
    fn absolute_handles_keep_signed_binding_options_and_ignore_repeats() -> anyhow::Result<()> {
        let mut input = Bindings {
            config: Some(openbve_formats::interface::Controls::parse(
                "REVERSER_ANY_POSITION, keyboard, F3, 0, -1\nPOWER_ANY_NOTCH, keyboard, F4, 0, 4\nBRAKE_ANY_NOTCH, joystick, 0, button, 0, 5",
            )?),
            ..Default::default()
        };
        assert_eq!(
            input.keyboard(F3, true, false),
            Some(Drive(Action::ReverserPosition(-1)))
        );
        assert_eq!(input.keyboard(F3, true, true), None);
        assert_eq!(
            input.keyboard(F4, true, false),
            Some(Drive(Action::PowerNotch(4)))
        );
        assert_eq!(
            input.sample(super::super::PAD_BUTTONS[0], [0.; 6], Camera::Cab),
            [Drive(Action::BrakeNotch(5))]
        );
        input.mode = Mode::Paused;
        assert_eq!(input.keyboard(F4, true, false), None);
        Ok(())
    }

    #[test]
    fn injected_combined_axis_obeys_deadzone_and_unplug() -> anyhow::Result<()> {
        let mut input = Bindings {
            single: true,
            deadzone: 0.15,
            config: Some(openbve_formats::interface::Controls::parse(
                "SINGLE_FULLAXIS, joystick, 0, axis, 0, -1, 0",
            )?),
            ..Default::default()
        };
        for (x, result) in [(-1., 32767), (0.05, 0), (1., -32767)] {
            assert_eq!(
                input.sample(0, [x, 0., 0., 0., 0., 0.], Camera::Cab),
                [Drive(Action::SingleAxis(result))]
            );
        }
        assert!(input.sample(0, [f32::NAN; 6], Camera::Cab).is_empty());
        Ok(())
    }
    #[test]
    fn single_handle_z_and_q_traverse_neutral() {
        let mut input = Bindings {
            single: true,
            ..Bindings::default()
        };
        let mut c = openbve_sim::Controls {
            emergency: true,
            brake: 8,
            ..Default::default()
        };
        for (key, count, expected) in [
            (KeyZ, 1, (0, 8)),
            (KeyZ, 7, (0, 1)),
            (KeyZ, 1, (0, 0)),
            (KeyZ, 5, (4, 0)),
            (KeyQ, 1, (3, 0)),
            (KeyA, 1, (2, 0)),
            (KeyQ, 2, (0, 0)),
            (KeyQ, 10, (0, 8)),
            (KeyA, 9, (0, 0)),
        ] {
            for step in 0..count {
                let Some(Drive(action)) = input.keyboard(key, true, step > 0) else {
                    unreachable!()
                };
                crate::engine::step_single(&mut c, action, 4, 8, false);
            }
            assert!(!c.emergency);
            assert_eq!((c.power, c.brake), expected);
            input.keyboard(key, false, false);
        }
    }

    #[test]
    fn combined_single_handle_steps_through_hold_both_ways() {
        use Action::*;
        let mut c = openbve_sim::Controls::default();
        // CabHandles.cs SinglePower/Neutral/Brake, SingleEmergency and HoldBrake.
        for (key, power, brake, hold, emergency) in [
            (PowerUp, 1, 0, false, false),
            (BrakeUp, 0, 0, false, false),
            (BrakeUp, 0, 0, true, false),
            (BrakeUp, 0, 1, false, false),
            (BrakeUp, 0, 2, false, false),
            (Emergency, 0, 2, false, true),
            (PowerUp, 0, 2, false, false),
            (Neutral, 0, 1, false, false),
            (Neutral, 0, 0, true, false),
            (Neutral, 0, 0, false, false),
            (HoldBrake, 0, 0, true, false),
            (PowerUp, 0, 0, false, false),
            (PowerUp, 1, 0, false, false),
            (HoldBrake, 0, 0, true, false),
            (BrakeUp, 0, 1, false, false),
            (PowerUp, 0, 0, true, false),
            (Emergency, 0, 2, false, true),
        ] {
            crate::engine::step_single(&mut c, key, 4, 2, true);
            assert_eq!(
                (c.power, c.brake, c.hold, c.emergency),
                (power, brake, hold, emergency)
            );
        }
    }
    #[test]
    fn single_handle_replays_compiled_train_manager_control_down() -> anyhow::Result<()> {
        use anyhow::Context;
        let trace = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../openbve-parity/tests/fixtures/physics/handles.txt"
        ));
        let mut c = openbve_sim::Controls::default();
        for (step, line) in trace.lines().enumerate() {
            let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
            let [key, power, brake, hold, emergency] = fields.as_slice() else {
                anyhow::bail!("invalid handle trace")
            };
            let name = match *key {
                "SinglePower" => "SINGLE_POWER",
                "SingleBrake" => "SINGLE_BRAKE",
                "SingleNeutral" => "SINGLE_NEUTRAL",
                "SingleEmergency" => "SINGLE_EMERGENCY",
                "HoldBrake" => "HOLD_BRAKE",
                _ => anyhow::bail!("unknown C# control {key}"),
            };
            let Drive(action) = digital(name, true, false).context("missing handle mapping")?
            else {
                anyhow::bail!("unexpected command")
            };
            crate::engine::step_single(&mut c, action, 4, 7, true);
            assert_eq!(
                (c.power, c.brake, c.hold, c.emergency),
                (
                    power.parse()?,
                    brake.parse()?,
                    *hold == "1",
                    *emergency == "1"
                ),
                "C# gesture {step} {key}"
            );
        }
        assert!(trace.lines().count() > 40);
        Ok(())
    }

    #[test]
    fn every_default_binding_dispatches_in_its_runtime_context() -> anyhow::Result<()> {
        use anyhow::Context;
        let config = openbve_formats::interface::Controls::read(
            &crate::ui::asset().join("Controls/Default.controls"),
        )?;
        assert!(config.bindings.len() >= 114);
        for b in &config.bindings {
            use openbve_formats::interface::ControlInput;
            let ControlInput::Keyboard { key, modifiers } = &b.input else {
                anyhow::bail!("unexpected device")
            };
            let code = default_key(key).with_context(|| format!("missing key {key}"))?;
            let mut input = Bindings {
                single: b.command.starts_with("SINGLE_"),
                mode: if matches!(
                    b.command.as_str(),
                    "MENU_UP" | "MENU_DOWN" | "MENU_ENTER" | "MENU_BACK"
                ) {
                    Mode::Menu
                } else {
                    Mode::Driving
                },
                config: Some(config.clone()),
                ..Default::default()
            };
            input
                .modifiers
                .set(ModifiersState::SHIFT, modifiers & 1 != 0);
            input
                .modifiers
                .set(ModifiersState::CONTROL, modifiers & 2 != 0);
            input.modifiers.set(ModifiersState::ALT, modifiers & 4 != 0);
            let expected = latch(&b.command)
                .map(virtual_down)
                .or_else(|| digital(&b.command, input.single, false))
                .with_context(|| format!("missing handler for {}", b.command))?;
            let dispatched = input
                .keyboard(code, true, false)
                .or_else(|| input.camera_keys.get(&code).copied().map(Drive));
            let expected = if code == F9 && *modifiers == 0 {
                Command::Menu(F9)
            } else {
                expected
            };
            assert_eq!(dispatched, Some(expected), "{}", b.command);
        }
        Ok(())
    }

    fn default_key(key: &str) -> Option<KeyCode> {
        [
            KeyA,
            KeyB,
            KeyC,
            KeyD,
            KeyE,
            KeyF,
            KeyG,
            KeyH,
            KeyI,
            KeyJ,
            KeyK,
            KeyL,
            KeyM,
            KeyN,
            KeyO,
            KeyP,
            KeyQ,
            KeyR,
            KeyS,
            KeyT,
            KeyU,
            KeyV,
            KeyW,
            KeyX,
            KeyY,
            KeyZ,
            Digit0,
            Digit1,
            Digit2,
            Digit3,
            Digit4,
            Digit5,
            Digit6,
            Digit7,
            Digit8,
            Digit9,
            Equal,
            Escape,
            Space,
            Insert,
            Delete,
            Home,
            End,
            PageUp,
            PageDown,
            Enter,
            Backspace,
            Pause,
            ArrowLeft,
            ArrowRight,
            ArrowUp,
            ArrowDown,
            F1,
            F2,
            F3,
            F4,
            F5,
            F6,
            F7,
            F8,
            F9,
            F10,
            F11,
            F12,
            Slash,
            Period,
            Comma,
            Semicolon,
            BracketLeft,
            BracketRight,
            Numpad0,
            Numpad1,
            Numpad2,
            Numpad3,
            Numpad4,
            Numpad5,
            Numpad6,
            Numpad7,
            Numpad8,
            Numpad9,
            NumpadEnter,
            NumpadAdd,
            NumpadSubtract,
            NumpadDecimal,
            NumpadMultiply,
            NumpadDivide,
        ]
        .into_iter()
        .find(|&k| super::super::key_name(k).eq_ignore_ascii_case(key))
    }

    #[test]
    fn supervision_balances_focus_loss_and_hold_aliases_share_a_handler() {
        let mut input = Bindings::default();
        assert_eq!(
            input.keyboard(Equal, true, false),
            Some(Drive(Action::DriverSupervision(true)))
        );
        assert_eq!(input.keyboard(Equal, true, true), None);
        assert_eq!(
            input.release_all().collect::<Vec<_>>(),
            vec![Drive(Action::DriverSupervision(false))]
        );
        assert_eq!(input.keyboard(Equal, false, false), None);
        for name in ["BRAKE_HOLD", "HOLD_BRAKE"] {
            assert_eq!(digital(name, true, false), Some(Drive(Action::HoldBrake)));
        }
    }

    #[test]
    fn default_controls_follow_reference_and_repeat_only_notches() {
        let mut input = Bindings::default();
        for (key, action) in [
            (KeyZ, Action::PowerUp),
            (BracketRight, Action::LocoBrake(1)),
            (BracketLeft, Action::LocoBrake(-1)),
            (KeyA, Action::PowerDown),
            (Period, Action::BrakeUp),
            (Comma, Action::BrakeDown),
            (Slash, Action::Emergency),
            (KeyF, Action::Forward),
            (KeyV, Action::Backward),
            (F5, Action::LeftDoors),
            (F6, Action::RightDoors),
            (F1, Action::Camera(Camera::Cab)),
            (F2, Action::Camera(Camera::Exterior)),
            (F3, Action::Camera(Camera::Track)),
            (NumpadEnter, Action::Horn),
        ] {
            assert_eq!(input.keyboard(key, true, false), Some(Drive(action)));
            let release = match key {
                F5 => Some(Drive(Action::Key(35, false))),
                F6 => Some(Drive(Action::Key(36, false))),
                NumpadEnter => Some(Drive(Action::ReleaseHorn(Horn::Primary))),
                KeyZ | KeyA => Some(Drive(Action::HandleReleased { power: true })),
                Period | Comma | Slash => Some(Drive(Action::HandleReleased { power: false })),
                _ => None,
            };
            assert_eq!(input.keyboard(key, false, false), release);
        }
        assert_eq!(input.keyboard(F5, true, true), None);
        assert_eq!(
            input.keyboard(KeyZ, true, true),
            Some(Drive(Action::PowerUp))
        );
        assert_eq!(input.keyboard(F10, true, false), Some(ToggleHud));
        input.modifiers = ModifiersState::CONTROL;
        assert_eq!(
            input.keyboard(KeyA, true, false),
            Some(Drive(Action::ToggleAi))
        );
        assert_eq!(input.keyboard(KeyA, true, true), None);
    }

    #[test]
    fn camera_keys_stay_down_independently_of_repeat_and_release() {
        let mut input = Bindings::default();
        input.keyboard(ArrowRight, true, false);
        input.keyboard(ArrowRight, true, true);
        input.keyboard(Numpad9, true, false);
        assert_eq!(input.camera_motion().yaw, 1.);
        assert_eq!(input.camera_motion().translation.z, 1.);
        input.keyboard(ArrowRight, false, false);
        assert_eq!(input.camera_motion().yaw, 0.);
        assert_eq!(input.camera_motion().translation.z, 1.);
        input.release_all().for_each(drop);
        assert_eq!(input.camera_motion().translation.z, 0.);
        input.modifiers = ModifiersState::CONTROL;
        assert_eq!(
            input.keyboard(ArrowRight, true, false),
            Some(Drive(Action::HeadOut(1)))
        );
        assert_eq!(input.camera_motion().yaw, 0.);
    }

    #[test]
    fn simultaneous_camera_rotate_and_move_survives_shared_virtual_key_repeat() {
        let mut input = Bindings::default();
        // With NumLock off on Windows, ArrowLeft/Numpad4 share VK_LEFT and
        // ArrowRight/Numpad6 share VK_RIGHT, so the second press arrives with repeat=true.
        input.keyboard(ArrowLeft, true, false);
        input.keyboard(Numpad4, true, true);
        let motion = input.camera_motion();
        assert_eq!(motion.yaw, -1.);
        assert_eq!(motion.translation.x, -1.);
        input.keyboard(ArrowLeft, false, false);
        let motion = input.camera_motion();
        assert_eq!(motion.yaw, 0.);
        assert_eq!(motion.translation.x, -1.);
        input.keyboard(Numpad4, false, false);
        assert_eq!(input.camera_motion().translation.x, 0.);

        // Reverse order: hold Numpad6 (move right), then press ArrowRight (rotate right).
        input.keyboard(Numpad6, true, false);
        input.keyboard(ArrowRight, true, true);
        let motion = input.camera_motion();
        assert_eq!(motion.yaw, 1.);
        assert_eq!(motion.translation.x, 1.);
        input.keyboard(Numpad6, false, false);
        input.keyboard(ArrowRight, false, false);
        assert_eq!(input.camera_motion().yaw, 0.);
        assert_eq!(input.camera_motion().translation.x, 0.);

        // Shared-VK digital commands (Home + Numpad7 POI next) also fire on initial press.
        assert_eq!(
            input.keyboard(Home, true, false),
            Some(Drive(Action::Key(3, true)))
        );
        assert_eq!(
            input.keyboard(Numpad7, true, true),
            Some(Drive(Action::PointOfInterest))
        );
        assert_eq!(input.keyboard(Numpad7, true, true), None);
    }

    #[test]
    fn context_hotkeys_keep_defaults_but_honor_reassignments() -> anyhow::Result<()> {
        let mut input = Bindings {
            view: Some((Camera::Cab, false)),
            ..Default::default()
        };
        assert_eq!(
            input.keyboard(F3, true, false),
            Some(Drive(Action::Camera(Camera::Track)))
        );
        input.view = Some((Camera::Exterior, true));
        assert_eq!(input.keyboard(F4, true, false), Some(Drive(Action::FlyBy)));
        assert_eq!(
            input.keyboard(PageDown, true, false),
            Some(Drive(Action::Car(1)))
        );
        assert_eq!(input.keyboard(PageDown, false, false), None);
        input.config = Some(openbve_formats::interface::Controls::parse(
            "POWER_INCREASE, keyboard, F3, 0\nMISC_PAUSE, keyboard, F4, 0\nSECURITY_B1, keyboard, PageDown, 0\nMENU_DOWN, keyboard, F3, 0",
        )?);
        assert_eq!(
            input.keyboard(F3, true, false),
            Some(Drive(Action::PowerUp))
        );
        assert_eq!(input.keyboard(F4, true, false), Some(Command::Menu(Pause)));
        assert_eq!(
            input.keyboard(PageDown, true, false),
            Some(Drive(Action::Key(3, true)))
        );
        input.mode = Mode::Menu;
        assert_eq!(
            input.keyboard(PageDown, false, false),
            Some(Drive(Action::Key(3, false)))
        );
        assert_eq!(
            input.keyboard(F3, true, false),
            Some(Command::Menu(ArrowDown))
        );
        Ok(())
    }

    #[test]
    fn controller_pause_menu_and_resume_do_not_leak_driving_inputs() -> anyhow::Result<()> {
        let mut input = Bindings {
            config: Some(openbve_formats::interface::Controls::parse(
                "MISC_PAUSE, joystick, 0, button, 0, 0\nMENU_ACTIVATE, joystick, 0, button, 1, 0\nMENU_ENTER, joystick, 0, button, 2, 0\nHORN_PRIMARY, joystick, 0, button, 2, 0\nMENU_DOWN, joystick, 0, hat, 0, 5, 0\nPOWER_INCREASE, joystick, 0, hat, 0, 5, 0\nBRAKE_HALFAXIS, joystick, 0, axis, 0, 1, 0",
            )?),
            ..Default::default()
        };
        let mut sample = |mode, buttons| {
            input.mode = mode;
            input.sample(buttons, [1.; 6], Camera::Cab)
        };
        assert_eq!(sample(Mode::Driving, 0x1000), [Command::Menu(Pause)]);
        assert!(sample(Mode::Paused, 0x1000).is_empty());
        assert!(sample(Mode::Paused, 0).is_empty());
        assert_eq!(sample(Mode::Paused, 0x1000), [Command::Menu(Pause)]);
        assert_eq!(sample(Mode::Driving, 0x2000), [Command::Menu(Escape)]);
        assert_eq!(sample(Mode::Menu, 2), [Command::Menu(ArrowDown)]);
        assert_eq!(sample(Mode::Menu, 0x4000), [Command::Menu(Enter)]);
        assert_eq!(
            sample(Mode::Driving, 0x4000),
            [Drive(Action::BrakeAxis(32767))]
        );
        Ok(())
    }

    #[test]
    fn horns_stop_on_last_release_or_focus_loss() {
        let mut input = Bindings::default();
        assert_eq!(
            input.keyboard(Enter, true, false),
            Some(Drive(Action::Horn))
        );
        assert_eq!(input.gamepad(0x4000, Camera::Cab).next(), None);
        assert_eq!(input.keyboard(Enter, false, false), None);
        input.mode = Mode::Menu;
        assert_eq!(
            input.gamepad(0, Camera::Cab).next(),
            Some(Drive(Action::ReleaseHorn(Horn::Primary)))
        );
        assert_eq!(
            input.keyboard(Enter, true, false),
            Some(Command::Menu(Enter))
        );
        assert_eq!(input.keyboard(Enter, false, false), None);
        input.mode = Mode::Driving;
        input.modifiers = ModifiersState::SHIFT;
        assert_eq!(
            input.keyboard(Enter, true, false),
            Some(Drive(Action::OtherHorn(Horn::Secondary)))
        );
        assert_eq!(
            input.release_all().collect::<Vec<_>>(),
            [Drive(Action::ReleaseHorn(Horn::Secondary))]
        );
    }

    #[test]
    fn security_keys_release_once_even_with_shared_gamepad_and_focus_loss() {
        let mut input = Bindings::default();
        assert_eq!(
            input.keyboard(Space, true, false),
            Some(Drive(Action::Key(0, true)))
        );
        assert_eq!(input.keyboard(Space, true, true), None);
        assert_eq!(input.gamepad(PAD_ACK, Camera::Cab).next(), None);
        assert_eq!(input.keyboard(Space, false, false), None);
        assert_eq!(
            input.keyboard(Digit0, true, false),
            Some(Drive(Action::Key(15, true)))
        );
        assert_eq!(
            input.release_all().collect::<Vec<_>>(),
            [Drive(Action::Key(0, false)), Drive(Action::Key(15, false))]
        );
        assert_eq!(input.release_all().next(), None);
    }

    #[test]
    fn default_pad_resumes_and_does_not_acknowledge_ats_when_selecting() {
        let mut input = Bindings {
            mode: Mode::Paused,
            ..Default::default()
        };
        assert_eq!(
            input.gamepad(0x10, Camera::Cab).next(),
            Some(Command::Menu(Pause))
        );
        input.mode = Mode::Driving;
        assert_eq!(input.gamepad(0x10, Camera::Cab).next(), None);
        input.mode = Mode::Menu;
        assert_eq!(
            input.gamepad(2, Camera::Cab).next(),
            Some(Command::Menu(ArrowDown))
        );
        assert_eq!(
            input.gamepad(PAD_ACK, Camera::Cab).collect::<Vec<_>>(),
            [Command::Menu(Enter)]
        );
        input.mode = Mode::Driving;
        assert_eq!(input.gamepad(PAD_ACK, Camera::Cab).next(), None);
        assert_eq!(input.gamepad(0, Camera::Cab).next(), None);
    }

    #[test]
    fn gamepad_edges_cycle_cameras_and_disconnect_releases_ats() {
        let mut input = Bindings::default();
        assert_eq!(
            input.gamepad(0x9200, Camera::Track).collect::<Vec<_>>(),
            [
                Drive(Action::BrakeUp),
                Drive(Action::Camera(Camera::Cab)),
                Drive(Action::Key(0, true))
            ]
        );
        assert_eq!(input.gamepad(0x9200, Camera::Cab).next(), None);
        assert_eq!(
            input.gamepad(0, Camera::Cab).next(),
            Some(Drive(Action::Key(0, false)))
        );
    }

    #[test]
    fn joystick_slot_capture_and_disconnect_release_only_its_binding() -> anyhow::Result<()> {
        let config =
            openbve_formats::interface::Controls::parse("SECURITY_A2, joystick, 1, button, 0, 0")?;
        let mut b = Bindings {
            config: Some(config),
            ..Default::default()
        };
        let pressed = Some((0x1000, [0.; 6]));
        assert!(b.sample_devices(&[pressed, None], Camera::Cab).is_empty());
        assert_eq!(
            b.sample_devices(&[None, pressed], Camera::Cab),
            [Drive(Action::Key(2, true))]
        );
        assert_eq!(
            b.sample_devices(&[pressed, None], Camera::Cab),
            [Drive(Action::Key(2, false))]
        );
        Ok(())
    }
    #[test]
    fn xinput_injection_respects_controls_edges_axes_hats_and_disconnect() -> anyhow::Result<()> {
        let config = openbve_formats::interface::Controls::parse(
            "SECURITY_A2, joystick, 0, button, 0, 0\nBRAKE_INCREASE, joystick, 0, axis, 1, -1, 0\nREVERSER_FORWARD, joystick, 0, hat, 0, 1, 0\nSECURITY_A2, keyboard, Delete, 0",
        )?;
        let mut b = Bindings {
            config: Some(config),
            deadzone: 0.65,
            ..Default::default()
        };
        let mut axes = [0.; 6];
        axes[1] = -0.6;
        assert_eq!(
            b.sample(0x1001, axes, Camera::Cab),
            [Drive(Action::Forward), Drive(Action::Key(2, true))]
        );
        assert!(b.sample(0x1001, axes, Camera::Cab).is_empty());
        axes[1] = -0.8;
        assert_eq!(
            b.sample(0x1000, axes, Camera::Cab),
            [Drive(Action::BrakeUp)]
        );
        assert_eq!(b.keyboard(Delete, true, false), None);
        // Return through the brake deadzone releases the supervision
        // input once while the shared ATS key remains latched.
        assert_eq!(
            b.sample(0, [0.; 6], Camera::Cab),
            [Drive(Action::HandleReleased { power: false })]
        );
        assert!(b.sample(0, [0.; 6], Camera::Cab).is_empty());
        assert_eq!(
            b.keyboard(Delete, false, false),
            Some(Drive(Action::Key(2, false)))
        );
        b.disabled = true;
        assert!(b.sample(0xffff, axes, Camera::Cab).is_empty());
        Ok(())
    }
    #[test]
    fn cpu_mode_has_an_unassigned_control_f12_fallback() {
        let mut keys = Bindings {
            modifiers: winit::keyboard::ModifiersState::CONTROL,
            ..Default::default()
        };
        assert!(matches!(
            keys.keyboard(KeyCode::F12, true, false),
            Some(Command::CpuMode)
        ));
        assert!(keys.keyboard(KeyCode::F12, true, true).is_none());
    }

    #[test]
    fn supplemental_shortcuts_do_not_collide_with_clock_or_f9_log() {
        use openbve_sim::CouplerEnd;
        let mut input = Bindings::default();
        for (key, mods, expected) in [
            (KeyC, 0, Drive(Action::CylinderCocks)),
            (KeyC, 2, Command::Clock),
            (KeyW, 0, Drive(Action::PlayMicSounds)),
            (Semicolon, 2, Drive(Action::Uncouple(CouplerEnd::Rear))),
            (Semicolon, 3, Drive(Action::Uncouple(CouplerEnd::Front))),
            (F9, 0, Command::Menu(F9)),
            (F9, 2, Command::SwitchMenu),
        ] {
            input.modifiers.set(ModifiersState::SHIFT, mods & 1 != 0);
            input.modifiers.set(ModifiersState::CONTROL, mods & 2 != 0);
            assert_eq!(input.keyboard(key, true, false), Some(expected));
            assert_eq!(input.keyboard(key, true, true), None);
            assert_eq!(input.keyboard(key, false, false), None);
        }
        for mode in [Mode::Paused, Mode::SwitchMap] {
            input.mode = mode;
            assert_eq!(input.keyboard(F9, true, false), Some(Command::SwitchMenu));
            input.modifiers = ModifiersState::empty();
            assert_eq!(input.keyboard(KeyW, true, false), None);
            assert_eq!(input.keyboard(KeyZ, true, false), None);
            input.modifiers = ModifiersState::CONTROL;
        }
    }

    #[test]
    fn display_commands_have_distinct_bindings_and_do_not_repeat() {
        let mut b = Bindings::default();
        for (key, expected) in [
            (F8, Command::RouteInfo),
            (F9, Command::Menu(F9)),
            (F10, ToggleHud),
            (F11, Command::Backface),
        ] {
            assert_eq!(b.keyboard(key, true, false), Some(expected));
            assert_eq!(b.keyboard(key, true, true), None);
        }
        b.modifiers = ModifiersState::CONTROL;
        for (key, expected) in [
            (KeyJ, Command::Fast),
            (KeyC, Command::Clock),
            (KeyX, Command::Fps),
            (F10, Command::Ats),
            (KeyQ, Command::Quit),
        ] {
            assert_eq!(b.keyboard(key, true, false), Some(expected));
            assert_eq!(b.keyboard(key, true, true), None);
        }
    }

    #[test]
    fn virtual_keys_wiper_and_modified_keys_balance_press_and_release() {
        let mut b = Bindings::default();
        assert_eq!(b.keyboard(KeyY, true, false), Some(Drive(Action::Wiper(1))));
        b.modifiers = ModifiersState::CONTROL;
        assert_eq!(
            b.keyboard(KeyY, false, false),
            Some(Drive(Action::Key(20, false)))
        );
        assert_eq!(
            b.keyboard(KeyY, true, false),
            Some(Drive(Action::Wiper(-1)))
        );
        assert_eq!(
            b.keyboard(KeyY, false, false),
            Some(Drive(Action::Key(21, false)))
        );
        assert_eq!(b.keyboard(KeyC, true, false), Some(Command::Clock));
        assert_eq!(b.keyboard(KeyF, true, false), Some(Command::Fullscreen));
    }

    #[test]
    fn headlight_toggle_and_beam_do_not_conflict_with_blowers_k() {
        let mut b = Bindings::default();
        // Plain K remains BLOWERS (virtual key 27) in OpenBVE Default.controls.
        assert_eq!(
            b.keyboard(KeyK, true, false),
            Some(Drive(Action::Key(27, true)))
        );
        assert_eq!(
            b.keyboard(KeyK, false, false),
            Some(Drive(Action::Key(27, false)))
        );
        // Shift+L toggles headlights, Shift+K switches Low/High beam cleanly.
        b.modifiers = ModifiersState::SHIFT;
        assert_eq!(
            b.keyboard(KeyL, true, false),
            Some(Drive(Action::HeadlightToggle))
        );
        assert_eq!(
            b.keyboard(KeyK, true, false),
            Some(Drive(Action::HeadlightBeam))
        );
    }
}
