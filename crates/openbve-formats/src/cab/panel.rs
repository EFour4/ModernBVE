//! Renderer-independent panel geometry and animation bindings, following
//! Train.OpenBve/Panel/{PanelCfgParser,Panel2CfgParser}.cs.
use super::{Block, blocks};
use crate::{
    FormatError,
    numeric::number,
    script::{Damping, FunctionScriptProgram as Program, ScriptState},
};
use std::f64::consts::{PI, TAU};
mod legacy;
mod subjects;
mod weather;
pub use legacy::parse_panel;
pub use weather::{DropSlot, Glass, Precipitation};

#[derive(Debug, Clone, Copy)]
pub struct CabContext {
    pub cars: usize,
    pub driver: usize,
    pub texture_width: u32,
    pub power_notches: u16,
    pub brake_notches: u16,
    pub air_brake: bool,
    pub hold_brake: bool,
}
impl Default for CabContext {
    fn default() -> Self {
        Self {
            cars: 1,
            driver: 0,
            texture_width: 0,
            power_notches: 0,
            brake_notches: 0,
            air_brake: false,
            hold_brake: false,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instrument {
    PilotLamp,
    Needle,
    DigitalGauge,
    LinearGauge,
    DigitalNumber,
    Timetable,
    BrakeIndicator,
    Atc,
}
use Instrument::*;
#[derive(Debug, Clone)]
pub struct Element {
    pub line: usize,
    pub kind: Instrument,
    pub subject: String,
    pub function: Option<String>,
    pub day: Option<String>,
    pub night: Option<String>,
    pub off: Option<String>,
    pub background: Option<String>,
    pub cover: Option<String>,
    pub transparent: [u8; 3],
    pub color: [u8; 3],
    pub location: [f64; 2],
    pub origin: Option<[f64; 2]>,
    pub layer: i32,
    pub size: [f64; 2],
    pub radius: f64,
    pub direction: [f64; 2],
    pub range: [f64; 2],
    pub angles: [f64; 2],
    pub step: f64,
    pub smoothed: bool,
    pub backstop: bool,
    pub damping: Option<Damping>,
    legacy_rpn: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Windscreen {
    pub transparent: [u8; 3],
    pub top_left: [f64; 2],
    pub bottom_right: [f64; 2],
    pub drops: u32,
    pub drop_size: u32,
    pub drop_life: f64,
    pub wipe_speed: f64,
    pub hold_time: f64,
    pub rest_right: bool,
    pub hold_right: bool,
    pub day_drops: Vec<String>,
    pub night_drops: Vec<String>,
    pub day_flakes: Vec<String>,
    pub night_flakes: Vec<String>,
    pub layer: i32,
}
#[derive(Debug, Clone)]
pub struct Panel {
    pub resolution: f64,
    pub bounds: [f64; 4],
    pub center: [f64; 2],
    pub origin: [f64; 2],
    pub day: Option<String>,
    pub night: Option<String>,
    pub transparent: [u8; 3],
    pub elements: Vec<Element>,
    pub windscreens: Vec<Windscreen>,
    pub blocks: Vec<Block>,
    pub warnings: Vec<String>,
    legacy_angles: Option<[f64; 2]>,
    legacy_top: f64,
}
/// Model-space quad with a pivot relative to the driver's car.
#[derive(Debug, Clone, Copy)]
pub struct Quad {
    pub pivot: [f64; 3],
    pub size: [f64; 2],
    pub relative_origin: [f64; 2],
}
impl Panel {
    fn new(source: &str) -> Self {
        let (blocks, warnings) = blocks(source, false);
        Self {
            resolution: 1024.,
            bounds: [0., 0., 1024., 1024.],
            center: [0., 512.],
            origin: [0., 512.],
            day: None,
            night: None,
            transparent: [0, 0, 255],
            elements: Vec::new(),
            windscreens: Vec::new(),
            blocks,
            warnings,
            legacy_angles: None,
            legacy_top: 0.,
        }
    }
    pub fn view_angles(&self, world_width: f64) -> [f64; 2] {
        let scale = world_width / self.resolution;
        self.legacy_angles.unwrap_or([
            ((self.center[0] - self.origin[0]) * scale).atan(),
            ((self.origin[1] - self.center[1]) * scale).atan(),
        ])
    }
    /// Width at 1 m eye distance, from the active field of view (radians).
    pub fn world_width(&self, aspect: f64, horizontal: f64, vertical: f64) -> f64 {
        if aspect >= 1. {
            2. * (horizontal * 0.5).tan()
        } else {
            2. * (vertical * 0.5).tan()
                * if self.legacy_angles.is_some() {
                    480. / 440.
                } else {
                    1.
                }
        }
    }
    pub fn camera_bounds(&self, world_width: f64) -> [[f64; 3]; 2] {
        let s = world_width / self.resolution;
        let [l, t, r, b] = self.bounds;
        [
            [(l - self.center[0]) * s, (self.center[1] - b) * s, 1.],
            [(r - self.center[0]) * s, (self.center[1] - t) * s, 1.],
        ]
    }
    /// Legacy instruments are positioned relative to the top of panel.bmp.
    pub fn set_background_height(&mut self, height: u32) {
        if self.legacy_angles.is_some() {
            self.legacy_top = 440. - f64::from(height);
        }
    }
    /// Panel2CfgParser.CreateElement in camera space. A layer is one micrometre.
    pub fn project(
        &self,
        e: &Element,
        texture: [f64; 2],
        driver: [f64; 3],
        world_width: f64,
    ) -> Quad {
        let [mut w, mut h] = texture;
        let [mut x, mut y] = e.location;
        y += self.legacy_top;
        let mut origin = [0.5, 0.5];
        match e.kind {
            Needle => {
                let [ox, oy] = e.origin.unwrap_or([w * 0.5, h * 0.5]);
                if w != 0. && h != 0. {
                    origin = [ox / w, oy / h];
                }
                if e.radius != 0. && oy != 0. {
                    w *= e.radius / oy;
                    h *= e.radius / oy;
                }
            }
            DigitalGauge => {
                w = 2. * e.radius;
                h = w;
            }
            _ => {
                if matches!(e.kind, Timetable | BrakeIndicator | DigitalNumber) {
                    if e.size[0] > 0. {
                        w = e.size[0];
                    }
                    if e.size[1] > 0. {
                        h = e.size[1];
                    }
                }
                x += w * 0.5;
                y += h * 0.5;
            }
        }
        let s = world_width / self.resolution;
        Quad {
            pivot: [
                driver[0] + (x - self.center[0]) * s,
                driver[1] + (self.center[1] - y) * s,
                driver[2] + (1. - f64::from(e.layer) * 1e-6),
            ],
            size: [w * s, h * s],
            relative_origin: origin,
        }
    }
}
impl Block {
    fn val(&self, key: &str) -> Option<&str> {
        self.values
            .get(key)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
    fn text(&self, key: &str) -> Option<String> {
        self.val(key).map(str::to_owned)
    }
    fn num(&self, key: &str, default: f64) -> f64 {
        self.val(key).and_then(number).unwrap_or(default)
    }
    fn flag(&self, key: &str) -> bool {
        self.val(key)
            .is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"))
    }
    fn vector(&self, key: &str) -> Option<[f64; 2]> {
        let (a, b) = self.val(key)?.split_once(',')?;
        Some([number(a)?, number(b)?])
    }
    fn color(&self, key: &str, default: [u8; 3]) -> [u8; 3] {
        self.val(key).and_then(rgb).unwrap_or(default)
    }
}
fn rgb(s: &str) -> Option<[u8; 3]> {
    if s.contains(',') {
        let mut it = s.split(',').map(|v| v.trim().parse().ok());
        Some([it.next()??, it.next()??, it.next()??])
    } else {
        let [_, r, g, b] = u32::from_str_radix(s.trim_start_matches('#'), 16)
            .ok()?
            .to_be_bytes();
        Some([r, g, b])
    }
}

impl Element {
    fn new(b: &Block, kind: Instrument) -> Self {
        Self {
            line: b.line,
            kind,
            subject: b
                .text("subject")
                .unwrap_or_else(|| "true".into())
                .to_ascii_lowercase(),
            function: b.text("function"),
            day: b.text("daytimeimage"),
            night: b.text("nighttimeimage"),
            off: None,
            background: None,
            cover: None,
            transparent: b.color("transparentcolor", [0, 0, 255]),
            color: b.color("color", [255; 3]),
            location: b.vector("location").unwrap_or_default(),
            origin: b.vector("origin"),
            layer: b.num("layer", 0.).round_ties_even() as i32,
            size: [b.num("width", 0.), b.num("height", 0.)],
            radius: b.num("radius", 0.),
            direction: b.vector("direction").unwrap_or([1., 0.]),
            range: [
                b.num("minimum", 0.),
                b.num("maximum", if kind == LinearGauge { 0. } else { 1000. }),
            ],
            angles: [
                b.num("initialangle", -120.).to_radians(),
                b.num("lastangle", 120.).to_radians(),
            ],
            step: b.num("step", 0.),
            smoothed: b.flag("smoothed"),
            backstop: b.flag("backstop"),
            damping: None,
            legacy_rpn: None,
        }
    }
    pub fn frame_count(&self, [w, h]: [u32; 2]) -> u32 {
        match self.kind {
            DigitalNumber => h.checked_div(self.size[1] as u32).unwrap_or_default(),
            BrakeIndicator => w.checked_div(self.size[0] as u32).unwrap_or_default(),
            Atc => w.checked_div(h).unwrap_or_default(),
            PilotLamp if self.off.is_some() => 2,
            _ => 1,
        }
    }
    /// Return the source rectangle [left, top, width, height] for an
    /// individual frame. Old digital indicators use the rightmost column.
    pub fn frame_clip(&self, [w, h]: [u32; 2], frame: u32) -> Option<[u32; 4]> {
        if frame >= self.frame_count([w, h]) {
            return None;
        }
        Some(match self.kind {
            DigitalNumber => {
                let width = match self.size[0] as u32 {
                    0 => w,
                    n => n.min(w),
                };
                let height = self.size[1] as u32;
                [w - width, frame * height, width, height]
            }
            BrakeIndicator => {
                let width = self.size[0] as u32;
                [frame * width, 0, width, h]
            }
            Atc => [frame * h, 0, h, h],
            _ => [0, 0, w, h],
        })
    }
    pub fn script_state(&self) -> ScriptState {
        let mut state = ScriptState::default();
        if self.backstop && self.kind == Needle {
            state.minimum = Some(self.angles[0]);
            state.maximum = Some(self.angles[1]);
        }
        state
    }
}
pub fn parse_panel2(source: &str) -> Panel {
    parse_panel2_with_hacks(source, true)
}

pub fn parse_panel2_with_hacks(source: &str, hacks: bool) -> Panel {
    let mut p = Panel::new(source);
    if let Some(b) = p.blocks.iter().find(|b| b.section == "this") {
        p.day = b.text("daytimeimage");
        p.night = b.text("nighttimeimage");
        // Panel2CfgParser.cs:55-58 allows a PilotLamp to supply the
        // complete face, with bounds still defined by [This].
        if p.day.is_some() || hacks {
            let res = b.num("resolution", 1024.);
            if res > 0. {
                p.resolution = res;
            }
            if res < 100. {
                p.warnings.push("panel resolution below 100".into());
            }
            p.center = b.vector("center").unwrap_or(p.center);
            p.origin = b.vector("origin").unwrap_or(p.origin);
            p.bounds = [
                b.num("left", 0.),
                b.num("top", 0.),
                b.num("right", 1024.),
                b.num("bottom", 1024.),
            ];
            p.transparent = b.color("transparentcolor", p.transparent);
        }
    }
    for b in &p.blocks {
        b.warn_unknown(&mut p.warnings, "resolution left right top bottom daytimeimage nighttimeimage
            transparentcolor center origin subject function location layer radius color initialangle
            lastangle minimum maximum naturalfreq dampingratio backstop smoothed width height direction
            interval step topleft bottomright numberofdrops dropsize droplife daytimedrops nighttimedrops
            daytimeflakes nighttimeflakes wipespeed wiperholdtime holdtime restposition holdposition");
        let kind = match b.section.as_str() {
            "this" => continue,
            "needle" => Needle,
            "pilotlamp" => PilotLamp,
            "lineargauge" => LinearGauge,
            "digitalnumber" => DigitalNumber,
            "digitalgauge" => DigitalGauge,
            "timetable" => Timetable,
            "windscreen" => {
                let [l, t, r, bot] = p.bounds;
                let right = |key| {
                    b.val(key)
                        .is_some_and(|s| s.eq_ignore_ascii_case("right") || s == "1")
                };
                let files = |key| {
                    b.val(key)
                        .into_iter()
                        .flat_map(|s| s.split(','))
                        .map(|s| s.trim().to_owned())
                        .collect()
                };
                let mut drops = b.num("numberofdrops", 16.) as u32;
                // A malformed count must not exhaust memory during panel load.
                if drops > 65_536 {
                    p.warnings.push(format!(
                        "line {}: excessive drop count {drops}, limiting to 65536",
                        b.line
                    ));
                    drops = 65_536;
                }
                let positive = |key, default| {
                    b.val(key)
                        .and_then(number)
                        .filter(|n| *n > 0.)
                        .unwrap_or(default)
                };
                p.windscreens.push(Windscreen {
                    transparent: b.color("transparentcolor", p.transparent),
                    top_left: b.vector("topleft").unwrap_or([l, t]),
                    bottom_right: b.vector("bottomright").unwrap_or([r, bot]),
                    drops,
                    drop_size: (positive("dropsize", 16.) as u32).max(1),
                    drop_life: positive("droplife", 10.),
                    wipe_speed: positive("wipespeed", 1.),
                    hold_time: b.num("wiperholdtime", b.num("holdtime", 1.)).max(0.),
                    rest_right: right("restposition"),
                    hold_right: right("holdposition"),
                    day_drops: files("daytimedrops"),
                    night_drops: files("nighttimedrops"),
                    day_flakes: files("daytimeflakes"),
                    night_flakes: files("nighttimeflakes"),
                    layer: b.num("layer", 0.) as i32,
                });
                continue;
            }
            _ => {
                p.warnings
                    .push(format!("line {}: unknown section {}", b.line, b.section));
                continue;
            }
        };
        let mut e = Element::new(b, kind);
        match kind {
            Needle => {
                if let (Some(f), Some(d)) = (
                    b.val("naturalfreq").and_then(number),
                    b.val("dampingratio").and_then(number),
                ) {
                    e.damping = Damping::new(f.abs(), d.abs()).ok();
                }
            }
            DigitalGauge => {
                for angle in &mut e.angles {
                    *angle += PI;
                }
            }
            DigitalNumber => e.size = [0., b.num("interval", 0.).round_ties_even()],
            _ => {}
        }
        let invalid = match kind {
            Timetable => e.size.iter().any(|s| *s <= 0.),
            DigitalGauge => e.radius == 0. || e.range[0] == e.range[1],
            DigitalNumber => e.size[1] <= 0.,
            LinearGauge => e.range[0] > e.range[1],
            _ => false,
        };
        if invalid || (!matches!(kind, Timetable | DigitalGauge) && e.day.is_none()) {
            p.warnings.push(format!(
                "line {}: invalid {kind:?} dimensions, range or image",
                b.line
            ));
            continue;
        }
        p.elements.push(e);
    }
    p
}
