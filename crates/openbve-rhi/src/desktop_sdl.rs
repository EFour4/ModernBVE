//! Audio and controller input only. Window events stay with winit and Vulkan.
use crate::{Result, RhiError};
use sdl2::{
    EventPump, GameControllerSubsystem,
    audio::{AudioQueue, AudioSpecDesired},
    controller::{Axis, Button, GameController},
};
use std::cell::RefCell;
#[path = "microphone.rs"]
mod microphone;
pub use microphone::MonoInput;

pub struct StereoOutput(AudioQueue<f32>);

impl StereoOutput {
    pub fn open() -> Result<Self> {
        let spec = AudioSpecDesired {
            freq: Some(48_000),
            channels: Some(2),
            samples: Some(512),
        };
        let queue = sdl2::init()
            .and_then(|sdl| sdl.audio())
            .and_then(|audio| audio.open_queue::<f32, _>(None, &spec))
            .map_err(RhiError::Audio)?;
        queue.resume();
        Ok(Self(queue))
    }

    pub fn submit(&mut self, stereo: &[[f32; 2]]) -> Result<()> {
        // Keep the same 100 ms latency cap as the WASAPI device on Windows.
        const LIMIT: usize = 4_800 * size_of::<[f32; 2]>();
        if size_of_val(stereo) <= LIMIT.saturating_sub(self.0.size() as usize) {
            self.0
                .queue_audio(stereo.as_flattened())
                .map_err(RhiError::Audio)?;
        }
        Ok(())
    }
}

struct Controllers {
    events: EventPump,
    subsystem: GameControllerSubsystem,
    active: Vec<GameController>,
}

impl Controllers {
    fn open() -> Option<Self> {
        let sdl = sdl2::init().ok()?;
        Some(Self {
            events: sdl.event_pump().ok()?,
            subsystem: sdl.game_controller().ok()?,
            active: Vec::new(),
        })
    }

    fn poll(&mut self) -> [Option<(u16, [f32; 6])>; 4] {
        // Drain hotplug events so the list of joysticks stays up to date.
        self.events.poll_iter().for_each(drop);
        self.subsystem.update();
        let count = self.subsystem.num_joysticks().unwrap_or_default();
        if self.active.len() != (count as usize).min(4) || self.active.iter().any(|p| !p.attached())
        {
            self.active = (0..count)
                .filter(|&i| self.subsystem.is_game_controller(i))
                .filter_map(|i| self.subsystem.open(i).ok())
                .take(4)
                .collect();
        }
        std::array::from_fn(|index| {
            self.active
                .get(index)
                .map(|pad| packet(|b| pad.button(b), |a| pad.axis(a)))
        })
    }
}

/// Match the XInput mask already used by the controls editor and .controls files.
fn packet(pressed: impl Fn(Button) -> bool, axis: impl Fn(Axis) -> i16) -> (u16, [f32; 6]) {
    use Button::*;
    let mut mask = 0;
    for (button, bit) in [
        (DPadUp, 0x0001),
        (DPadDown, 0x0002),
        (DPadLeft, 0x0004),
        (DPadRight, 0x0008),
        (Start, 0x0010),
        (Back, 0x0020),
        (LeftStick, 0x0040),
        (RightStick, 0x0080),
        (LeftShoulder, 0x0100),
        (RightShoulder, 0x0200),
        (A, 0x1000),
        (B, 0x2000),
        (X, 0x4000),
        (Y, 0x8000),
    ] {
        if pressed(button) {
            mask |= bit;
        }
    }
    // SDL sticks are positive down, XInput is positive up.
    let normalized = |a| (f32::from(axis(a)) / 32767.).max(-1.);
    (
        mask,
        [
            normalized(Axis::LeftX),
            -normalized(Axis::LeftY),
            normalized(Axis::RightX),
            -normalized(Axis::RightY),
            normalized(Axis::TriggerLeft).max(0.),
            normalized(Axis::TriggerRight).max(0.),
        ],
    )
}

pub fn controller_state() -> Option<(u16, [f32; 6])> {
    controller_states()[0]
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileVersionInfo {
    pub description: String,
    pub version: String,
    pub copyright: String,
    pub company: String,
}

pub fn pe_version_info(_path: &std::path::Path) -> Option<FileVersionInfo> {
    None
}

fn zenity(args: &[&str]) -> Result<Option<std::path::PathBuf>> {
    let out = std::process::Command::new("zenity")
        .args(args)
        .output()
        .map_err(|e| RhiError::Unavailable(e.to_string()))?;
    if !out.status.success() {
        return Ok(None);
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok((!path.is_empty()).then(|| std::path::PathBuf::from(path)))
}

pub fn pick_folder(
    title: &str,
    _initial: Option<&std::path::Path>,
) -> Result<Option<std::path::PathBuf>> {
    zenity(&["--file-selection", "--directory", "--title", title])
}

pub fn pick_file(
    title: &str,
    _initial: Option<&std::path::Path>,
    _filters: &[(&str, &str)],
) -> Result<Option<std::path::PathBuf>> {
    zenity(&["--file-selection", "--title", title])
}

pub fn save_file(
    title: &str,
    _initial: Option<&std::path::Path>,
    default_name: &str,
    _filters: &[(&str, &str)],
) -> Result<Option<std::path::PathBuf>> {
    zenity(&[
        "--file-selection",
        "--save",
        "--confirm-overwrite",
        "--title",
        title,
        "--filename",
        default_name,
    ])
}

pub fn controller_states() -> [Option<(u16, [f32; 6])>; 4] {
    thread_local! {
        static PADS: RefCell<Option<Controllers>> = RefCell::new(Controllers::open());
    }
    PADS.with(|pads| {
        pads.borrow_mut()
            .as_mut()
            .map_or([None; 4], Controllers::poll)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdl_gamepad_uses_xinput_axes_and_button_mask() {
        let state = packet(
            |b| matches!(b, Button::DPadUp | Button::A | Button::RightShoulder),
            |a| match a {
                Axis::LeftX | Axis::LeftY => i16::MIN,
                Axis::RightY | Axis::TriggerRight => i16::MAX,
                _ => 0,
            },
        );
        assert_eq!(state, (0x1201, [-1., 1., 0., -1., 0., 1.]));
    }
}
