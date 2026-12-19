//! Optional vendor reconstruction runs before native-resolution HUD composition.
use crate::{Result, RhiError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum Reconstruction {
    #[default]
    Native,
    Dlss,
    Dlaa,
    Fsr3,
    FsrNative,
    // The numeric order is part of temporal/bridge.h.
    DlssRR,
    DlaaRR,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u32)]
pub enum Generation {
    #[default]
    Off,
    Dlss,
    Fsr3,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TemporalTuning {
    /// DLSSMode values. Zero uses Quality. Native uses a distinct Reconstruction.
    pub profile: u8,
    pub preset: u8,
    pub rr_preset: u8,
    pub sharpness: u8,
    pub multiplier: u8,
    pub reflex: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TemporalOptions {
    pub tuning: TemporalTuning,
    pub reconstruction: Reconstruction,
    pub generation: Generation,
}
impl TemporalOptions {
    pub fn parse(up: &str, fg: &str) -> Result<Self> {
        use Reconstruction::*;
        let reconstruction = match up.to_ascii_lowercase().as_str() {
            "off" | "native" => Native,
            "dlss" | "dlss4" => Dlss,
            "dlaa" => Dlaa,
            "fsr3" => Fsr3,
            "fsr3-native" => FsrNative,
            "dlss-rr" => DlssRR,
            "dlaa-rr" => DlaaRR,
            _ => {
                return Err(RhiError::Invalid(
                    "expected native, dlss, dlaa, dlss-rr, dlaa-rr, fsr3 or fsr3-native",
                ));
            }
        };
        let generation = match fg.to_ascii_lowercase().as_str() {
            "off" => Generation::Off,
            "dlss" => Generation::Dlss,
            "fsr3" => Generation::Fsr3,
            _ => {
                return Err(RhiError::Invalid(
                    "frame generation must be off, dlss or fsr3",
                ));
            }
        };
        if matches!(
            (reconstruction, generation),
            (Dlss | Dlaa | DlssRR | DlaaRR, Generation::Fsr3)
                | (Fsr3 | FsrNative, Generation::Dlss)
        ) {
            return Err(RhiError::Invalid(
                "use the same vendor for reconstruction and frame generation",
            ));
        }
        Ok(Self {
            reconstruction,
            generation,
            tuning: TemporalTuning::default(),
        })
    }
    pub fn compute_upscale(self) -> bool {
        matches!(
            self.reconstruction,
            Reconstruction::Fsr3 | Reconstruction::FsrNative
        ) && self.generation == Generation::Off
    }
    pub fn vendor(self) -> bool {
        self.enabled() && !self.compute_upscale()
    }
    pub fn enabled(self) -> bool {
        self.reconstruction != Reconstruction::Native || self.generation != Generation::Off
    }
    pub fn ray_reconstruction(self) -> bool {
        matches!(
            self.reconstruction,
            Reconstruction::DlssRR | Reconstruction::DlaaRR
        )
    }
    pub fn render_extent(self, output: [u32; 2]) -> [u32; 2] {
        match self.reconstruction {
            Reconstruction::Dlss | Reconstruction::DlssRR | Reconstruction::Fsr3 => {
                let (numerator, divisor) = match self.tuning.profile {
                    1 => (1, 2),
                    2 => (10, 17),
                    4 => (1, 3),
                    5 => (10, 13),
                    _ => (2, 3),
                };
                output.map(|n| ((u64::from(n) * numerator + divisor / 2) / divisor).max(1) as u32)
            }
            _ => output,
        }
    }
}
/// Shared with temporal/bridge.cpp. Offsets are words, vectors are in input pixels.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct TemporalFrame {
    pub input: [u32; 2],
    pub display: [u32; 2],
    pub color: u32,
    pub depth: u32,
    pub motion: u32,
    pub output: u32,
    pub jitter: [f32; 2],
    pub near: f32,
    pub far: f32,
    pub fov: f32,
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub reset: u32,
}

#[test]
fn reconstruction_sizes_keep_native_aa_and_generation_independent() -> Result<()> {
    let size = [2560, 1392];
    for mode in ["dlss4", "fsr3", "dlss-rr"] {
        assert_eq!(
            TemporalOptions::parse(mode, "off")?.render_extent(size),
            [1707, 928]
        );
    }
    for (up, fg) in [
        ("dlaa", "dlss"),
        ("dlaa-rr", "off"),
        ("fsr3-native", "fsr3"),
        ("native", "dlss"),
        ("native", "off"),
    ] {
        assert_eq!(TemporalOptions::parse(up, fg)?.render_extent(size), size);
    }
    assert!(TemporalOptions::parse("dlss", "fsr3").is_err());
    assert!(TemporalOptions::parse("dlaa-rr", "fsr3").is_err());
    assert!(TemporalOptions::parse("dlss-rr", "dlss")?.ray_reconstruction());
    assert!(TemporalOptions::parse("invalid", "off").is_err());
    Ok(())
}
