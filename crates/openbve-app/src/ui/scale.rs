//! Layout is in 96-DPI units. The swapchain, glyph atlas and cab stay in physical pixels.
use super::Rect;
use openbve_formats::interface::Options;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleChoice {
    Windows,
    Percent(u16),
}

impl ScaleChoice {
    pub fn read(options: &Options) -> Self {
        if let Some(value) = options.get("display", "uiScalePercent") {
            return value
                .trim_end_matches('%')
                .parse::<u16>()
                .ok()
                .filter(|n| (75..=300).contains(n))
                .map_or(Self::Windows, Self::Percent);
        }
        // Options.cs writes an integer factor, earlier Rust builds also stored fractions.
        let Some(n) = options
            .get("display", "uiscalefactor")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|n| (0.75..=3.).contains(n) && *n != 1.)
        else {
            return Self::Windows;
        };
        Self::Percent((100. * n).round() as u16)
    }
    pub fn label(self) -> String {
        match self {
            Self::Windows if cfg!(windows) => "Windows DPI (Auto)".to_owned(),
            Self::Windows => "System DPI (Auto)".to_owned(),
            Self::Percent(p) => format!("{p}%"),
        }
    }
    pub fn resolve(self, dpi: f64) -> Scale {
        match self {
            Self::Windows if dpi.is_finite() && dpi > 0. => Scale(dpi.clamp(0.75, 5.)),
            Self::Windows => Scale::ONE,
            Self::Percent(p) => Scale(f64::from(p) / 100.),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale(f64);
impl Scale {
    pub const ONE: Self = Self(1.);
    pub fn fit(self, size: [u32; 2], minimum: [u32; 2]) -> Self {
        Self(
            self.0
                .min(size[0] as f64 / minimum[0] as f64)
                .min(size[1] as f64 / minimum[1] as f64)
                .max(0.25),
        )
    }
    pub fn physical(self, x: i32) -> i32 {
        (f64::from(x) * self.0).round() as i32
    }
    pub fn extent(self, size: [u32; 2]) -> [i32; 2] {
        size.map(|n| (f64::from(n) / self.0).ceil() as i32)
    }
    pub fn pointer(self, position: [f64; 2]) -> [i32; 2] {
        position.map(|p| ((p.floor() + 0.5) / self.0).ceil() as i32 - 1)
    }
    pub fn rect(self, [x, y, w, h]: Rect) -> Rect {
        let (left, top) = (self.physical(x), self.physical(y));
        [
            left,
            top,
            (self.physical(x + w) - left).max(i32::from(w > 0)),
            (self.physical(y + h) - top).max(i32::from(h > 0)),
        ]
    }
    pub fn factor(self) -> f32 {
        self.0 as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_and_override_roundtrip() -> anyhow::Result<()> {
        let mut options = Options::default();
        let auto = ScaleChoice::read(&options);
        assert_eq!(auto.resolve(1.25).physical(100), 125);
        assert_eq!(auto.resolve(2.).physical(100), 200);
        options.set("display", "uiscalefactor", "1.5")?;
        assert_eq!(ScaleChoice::read(&options), ScaleChoice::Percent(150));
        options.set("display", "uiScalePercent", "100")?;
        assert_eq!(ScaleChoice::read(&options).resolve(1.75), Scale::ONE);
        options.set("display", "uiScalePercent", "auto")?;
        assert_eq!(ScaleChoice::read(&options).resolve(1.75).physical(100), 175);
        Ok(())
    }
    #[test]
    fn fractional_boundaries_share_edges_and_invert_clicks() {
        for percent in [75, 100, 110, 125, 150, 175, 200, 250, 300] {
            let scale = ScaleChoice::Percent(percent).resolve(1.);
            for left in 0..90 {
                let [x, y, w, h] = scale.rect([left, 43, 17, 23]);
                assert_eq!(x + w, scale.rect([left + 17, 43, 12, 23])[0]);
                for p in x..x + w {
                    let [a, b] = scale.pointer([f64::from(p), f64::from(y + h - 1)]);
                    assert!((left..left + 17).contains(&a) && (43..66).contains(&b));
                }
            }
        }
    }
}
