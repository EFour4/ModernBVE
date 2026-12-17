//! Winit event handling and presentation of a simulator frame.
use crate::{Camera, Engine};
use anyhow::Result;

mod hud;
#[cfg(windows)]
mod present;
#[cfg(all(test, windows))]
mod smoke;
#[cfg(windows)]
pub use openbve_rhi::PresentDevice as DesktopDevice;
#[cfg(windows)]
pub use present::FRAGMENT;
#[cfg(not(windows))]
pub trait DesktopDevice {}
#[cfg(not(windows))]
impl<D: openbve_rhi::Device> DesktopDevice for D {}

pub enum Output {
    Readback,
    Capture,
    #[cfg(windows)]
    Window {
        handle: openbve_rhi::WindowHandle,
        dpi: f64,
        extent: [u32; 2],
        fps: Option<f64>,
    },
}
#[cfg(any(windows, test))]
mod input;
pub const PAD_BUTTONS: [u16; 10] = [
    0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 32, 16, 64, 128,
];
pub const PAD_HAT: [u16; 9] = [0, 1, 9, 8, 10, 2, 6, 4, 5];
#[cfg(windows)]
pub fn modifier_bits(m: winit::keyboard::ModifiersState) -> i32 {
    i32::from(m.shift_key()) + 2 * i32::from(m.control_key()) + 4 * i32::from(m.alt_key())
}
#[cfg(windows)]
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

#[cfg(windows)]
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
