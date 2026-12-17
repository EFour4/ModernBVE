//! Keyboard defaults from assets/Controls/Default.controls. Keep security
//! switches latched until release, as in ProcessControls.Digital.cs.

use crate::{Action, Camera};
use winit::keyboard::{KeyCode, ModifiersState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Drive(Action),
    ToggleHud,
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

fn digital(name: &str, single: bool, repeat: bool) -> Option<Command> {
    Some(match name {
        "POWER_INCREASE" if !single => Drive(Action::PowerUp),
        "POWER_DECREASE" if !single => Drive(Action::PowerDown),
        "BRAKE_DECREASE" => Drive(Action::BrakeDown),
        "BRAKE_INCREASE" => Drive(Action::BrakeUp),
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
        "BRAKE_EMERGENCY" | "SINGLE_EMERGENCY" => Drive(Action::Emergency),
        "REVERSER_FORWARD" => Drive(Action::Forward),
        "REVERSER_BACKWARD" => Drive(Action::Backward),
        "CAMERA_RESET" => Drive(Action::ResetCamera),
        "CAMERA_HEADOUT_LEFT" => Drive(Action::HeadOut(-1)),
        "CAMERA_HEADOUT_RIGHT" => Drive(Action::HeadOut(1)),
        "CAMERA_RESTRICTION" => Drive(Action::CameraRestriction),
        "ACCESSIBILITY_CURRENT_SPEED" => Drive(Action::ReadSpeed),
        "ACCESSIBILITY_NEXT_SIGNAL" => Drive(Action::ReadSignal),
        "ACCESSIBILITY_NEXT_STATION" => Drive(Action::ReadStation),
        "ACCESSIBILITY_NEXT_LIMIT" => Drive(Action::ReadLimit),
        "MISC_CPUMODE" => Command::CpuMode,
        "SHOW_EVENTS" => Drive(Action::ShowEvents),
        "CAMERA_INTERIOR" => Drive(Action::Camera(Camera::Cab)),
        "CAMERA_EXTERIOR" => Drive(Action::Camera(Camera::Exterior)),
        "CAMERA_TRACK" => Drive(Action::Camera(Camera::Track)),
        "CAMERA_FLYBY" => Drive(Action::FlyBy),
        "CAMERA_POI_NEXT" => Drive(Action::PointOfInterest),
        "DOORS_LEFT" => Drive(Action::LeftDoors),
        "DOORS_RIGHT" => Drive(Action::RightDoors),
        "HORN_SECONDARY" => Drive(Action::OtherHorn(openbve_plugin_host::Horn::Secondary)),
        "HORN_MUSIC" => Drive(Action::OtherHorn(openbve_plugin_host::Horn::Music)),
        "HORN_PRIMARY" => Drive(Action::Horn),
        "MISC_AI" => Drive(Action::ToggleAi),
        "MISC_MUTE" => Drive(Action::ToggleMute),
        "DEVICE_CONSTSPEED" => Drive(Action::ToggleConstantSpeed),
        "TIMETABLE_TOGGLE" => Drive(Action::ToggleTimetable),
        "MISC_INTERFACE" => ToggleHud,
        "MISC_FULLSCREEN" => Command::Fullscreen,
        "MISC_FPS" | "DEBUG_ATS" => ToggleHud,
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
        "ROUTE_INFORMATION" => Command::Menu(KeyCode::F9),
        "CAMERA_POI_PREVIOUS" => Drive(Action::PreviousPoint),
        "MISC_QUIT" => Quit,
        _ => return None,
    })
}
// Translations.SecurityToVirtualKey and OpenBveApi/Runtime/System/VirtualKeys.cs
fn virtual_key(name: &str) -> Option<usize> {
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
    ]
    .iter()
    .position(|&s| s == name)
    .map(|i| 20 + i)
}
#[derive(Default)]
pub(super) struct Bindings {
    pub modifiers: ModifiersState,
    pub single: bool,
    pub config: Option<openbve_formats::interface::Controls>,
    held: std::collections::HashMap<KeyCode, usize>,
    keys: u64,
    pad_keys: u64,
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
        _ => Drive(Action::Key(index as i32, true)),
    }
}
impl Bindings {
    pub fn sample(&mut self, buttons: u16, axes: [f32; 6], camera: Camera) -> Vec<Command> {
        use openbve_formats::interface::ControlInput;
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
            if device != "0" && !device.eq_ignore_ascii_case("xinput") {
                continue;
            }
            let Ok(n) = usize::try_from(*element) else {
                continue;
            };
            mapped = true;
            // ProcessControls.Analog.cs. Full axes use [-1,1], while
            // half axes measure only motion in the configured direction.
            if component == "axis"
                && let Some(&value) = axes.get(n)
                && value.is_finite()
            {
                let threshold = self.deadzone.clamp(0., 0.99);
                let directed = value * direction.signum() as f32;
                let v = directed.signum()
                    * ((directed.abs() - threshold) / (1. - threshold)).clamp(0., 1.);
                let scaler = |x: f32| (x * 32767.).round_ties_even() as i16;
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
                continue;
            }
            active.push(row);
            if let Some(k) = virtual_key(&binding.command) {
                keys |= 1 << k;
            } else if !self.active.contains(&row)
                && let Some(cmd) = digital(&binding.command, self.single, false)
            {
                events.push(cmd);
            }
        }
        if !mapped {
            return self.gamepad(buttons, camera).collect();
        }
        self.active = active;
        self.pad_keys = keys;
        let current = self.security();
        for k in 0..39 {
            if (previous ^ current) & (1 << k) != 0 {
                events.push(if current & (1 << k) != 0 {
                    virtual_down(k)
                } else {
                    Drive(Action::Key(k as i32, false))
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
            let index = self.held.remove(&code)?;
            let prev = self.security();
            if !self.held.values().any(|&i| i == index) {
                self.keys &= !(1 << index);
            }
            return (self.security() != prev).then_some(Drive(Action::Key(index as i32, false)));
        }
        if self.config.is_none() {
            // Runtime passes the user configuration at window creation.
            // Standalone input tests always start from the shipped defaults.
            self.config = openbve_formats::interface::Controls::read(
                &crate::ui::asset().join("Controls/Default.controls"),
            )
            .ok();
        }
        let name = super::key_name(code);
        let mods = super::modifier_bits(self.modifiers);
        for b in &self.config.as_ref()?.bindings {
            let ControlInput::Keyboard { key, modifiers } = &b.input else {
                continue;
            };
            if *modifiers != mods || !name.eq_ignore_ascii_case(key) {
                continue;
            }
            if let Some(index) = virtual_key(&b.command) {
                if repeat {
                    return None;
                }

                let prev = self.security();
                self.keys |= 1 << index;
                self.held.insert(code, index);
                return (prev != self.security()).then_some(virtual_down(index));
            }
            if let Some(cmd) = digital(&b.command, self.single, repeat) {
                return Some(cmd);
            }
        }
        None
    }

    pub fn gamepad(&mut self, state: u16, camera: Camera) -> impl Iterator<Item = Command> + use<> {
        let previous = self.security();
        let pressed = state & !self.buttons;
        self.buttons = state;
        self.pad_keys = u64::from(state & PAD_ACK != 0) | (u64::from((state >> 6) & 3) << 35);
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
            (0x4000, Drive(Action::Horn)),
            (0x8000, Drive(Action::Camera(next))),
        ];
        let current = self.security();
        let transitions = [0, 35, 36].into_iter().filter_map(move |k| {
            if (previous ^ current) & (1 << k) == 0 {
                return None;
            }
            Some(if current & (1 << k) != 0 {
                virtual_down(k)
            } else {
                Drive(Action::Key(k as i32, false))
            })
        });
        switches
            .into_iter()
            .filter_map(move |(mask, command)| (pressed & mask != 0).then_some(command))
            .chain(transitions)
    }

    pub fn release_all(&mut self) -> impl Iterator<Item = Command> + use<> {
        let previous = self.security();
        self.keys = 0;
        self.buttons = 0;
        self.pad_keys = 0;
        self.active.clear();
        self.modifiers = ModifiersState::empty();
        self.held.clear();
        (0..39).filter_map(move |index| {
            (previous & (1 << index) != 0).then_some(Drive(Action::Key(index, false)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;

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
    fn default_controls_follow_reference_and_repeat_only_notches() {
        let mut input = Bindings::default();
        for (key, action) in [
            (KeyZ, Action::PowerUp),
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
}
