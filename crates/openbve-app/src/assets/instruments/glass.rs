//! Panel2CfgParser.cs:587–713. A drop and a snowflake share a slot.
use super::{Images, Inputs, Sprite, Ui};
use openbve_formats::cab::{self, Glass, Precipitation, Windscreen};

type Variant = [Option<Sprite>; 2];
pub(super) struct Screen {
    pub state: Glass,
    pub config: Windscreen,
    rain: Vec<Variant>,
    snow: Vec<Variant>,
    carry: f64,
}

impl Screen {
    pub fn load(config: Windscreen, images: &mut Images<'_>) -> Self {
        let root = crate::ui::asset().join("Compatibility").join("Windscreen");
        let mut variants = |name: &str, day: &[String], night: &[String]| {
            let count = day.len().max(night.len());
            let count = if count == 0 { 4 } else { count };
            (0..count)
                .map(|i| {
                    [("Day", day), ("Night", night)].map(|(folder, list)| {
                        let custom = list
                            .get(i)
                            .filter(|p| !p.is_empty())
                            .and_then(|p| cab::resolve_asset(&images.files, p).ok())
                            .map(|p| p.0)
                            .filter(|p| p.is_file());
                        let path = custom.unwrap_or_else(|| {
                            root.join(folder).join(format!("{name}{}.png", 1 + i % 4))
                        });
                        images.path(path, config.transparent)
                    })
                })
                .collect::<Vec<_>>()
        };
        let rain = variants("drop", &config.day_drops, &config.night_drops);
        let snow = variants("flake", &config.day_flakes, &config.night_flakes);
        let state = Glass::new(&config, rain.len().max(snow.len()), 0);
        Self {
            state,
            config,
            rain,
            snow,
            carry: 0.,
        }
    }
    pub fn update(&mut self, host: Inputs<'_>, dt: f64) {
        // Advance the mechanical timer in simulation-sized steps even when
        // presentation is slower than the fixed rate of the train.
        const STEP: f64 = 1. / 120.;
        self.carry += dt;
        while self.carry + 1e-9 >= STEP {
            self.state
                .update(&self.config, STEP, host.wiper_speed, host.weather);
            self.carry -= STEP;
        }
    }
    pub fn draw(&self, ui: &mut Ui, at: impl Fn(f64, f64) -> [f64; 2], scale: f64, night: u8) {
        let size = f64::from(self.config.drop_size) * scale;
        for slot in self.state.slots() {
            let variants = match slot.visible {
                Some(Precipitation::Rain) => &self.rain,
                Some(Precipitation::Snow) => &self.snow,
                None => continue,
            };
            let pair = variants[slot.texture % variants.len()];
            let [x, y] = at(slot.position[0], slot.position[1]);
            let rect = [x, y, size, size].map(|v| v.round().clamp(-1e7, 1e7) as i32);
            for (sprite, alpha) in pair.into_iter().zip([255, night]) {
                if let Some(s) = sprite
                    && alpha > 0
                {
                    ui.batch
                        .sprite(rect, s, u32::from_le_bytes([255, 255, 255, alpha]));
                }
            }
        }
    }
}
