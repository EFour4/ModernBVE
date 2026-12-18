//! Winit event handling and presentation of a simulator frame.
use crate::{Camera, Engine};
use anyhow::Result;

mod hud;
mod present;
#[cfg(all(test, windows))]
mod smoke;
pub use openbve_rhi::PresentDevice as DesktopDevice;
pub use present::FRAGMENT;

#[derive(Clone)]
pub enum Output {
    Readback,
    /// Service pending GPU queries without a redundant full-frame copy.
    Debug,
    /// A snapshot separated by an arbitrary number of unrendered ticks.
    Capture,
    /// The last frame of a contiguous sequence, keeping temporal history.
    Composited,
    Window {
        handle: openbve_rhi::WindowHandle,
        dpi: f64,
        extent: [u32; 2],
        fps: Option<f64>,
    },
}
mod input;
pub const PAD_BUTTONS: [u16; 10] = [
    0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 32, 16, 64, 128,
];
pub const PAD_HAT: [u16; 9] = [0, 1, 9, 8, 10, 2, 6, 4, 5];
pub fn modifier_bits(m: winit::keyboard::ModifiersState) -> i32 {
    i32::from(m.shift_key()) + 2 * i32::from(m.control_key()) + 4 * i32::from(m.alt_key())
}
mod window;

pub struct View {
    /// Top-down RHI readback in 0x00RRGGBB format.
    pub pixels: Vec<u32>,
    pub width: u32,
    pub height: u32,
    pub diagnostics: Vec<String>,
    pub camera: Camera,
}

impl View {
    pub fn compose(
        &self,
        dimensions: [u32; 2],
        pixels: &mut Vec<u32>,
        fps: Option<f64>,
    ) -> Result<()> {
        hud::compose(self, dimensions, pixels, fps)
    }
}

pub fn run(
    engine: Engine<'_>,
    events: &mut winit::event_loop::EventLoop<()>,
    names: [String; 2],
) -> Result<crate::Next> {
    window::run(engine, events, names)
}

pub fn key_name(code: winit::keyboard::KeyCode) -> String {
    if code == winit::keyboard::KeyCode::Equal {
        return "Plus".to_owned();
    }
    if code == winit::keyboard::KeyCode::BracketRight {
        return "RBracket".to_owned();
    }
    let s = format!("{code:?}");
    if s.starts_with("Key") && s.len() == 4 {
        return s[3..].to_owned();
    }
    s.replace("Digit", "Number")
        .replace("NumpadDecimal", "KeypadPeriod")
        .replace("NumpadAdd", "KeypadPlus")
        .replace("NumpadSubtract", "KeypadMinus")
        .replace("Numpad", "Keypad")
        .replace("Arrow", "")
}
