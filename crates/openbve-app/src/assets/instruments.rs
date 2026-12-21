//! Train.OpenBve/Panel/{Panel2CfgParser,PanelCfgParser}.cs. Texture frames
//! stay at their original resolution in the append-only UI atlas.
use super::Inputs;
mod glass;
use crate::ui::Ui;
use anyhow::Result;
use glass::Screen;
use openbve_formats::{
    cab::{self, CabContext, Element, Instrument, Panel},
    script::{FunctionScriptProgram, ScriptState},
    texture::load_texture,
    vfs::AssetVfs,
};
use openbve_render::ui::Sprite;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Instruments {
    folder: PathBuf,
    face: Option<Face>,
    strict: bool,
}
impl Instruments {
    pub(crate) fn panel(&self) -> Option<&Panel> {
        self.face.as_ref().map(|f| &f.panel)
    }
    pub fn reset_clock(&mut self) {
        if let Some(face) = &mut self.face {
            face.time = None;
        }
    }
    pub fn advance_weather(&mut self, inputs: Inputs<'_>) {
        if let Some(face) = &mut self.face {
            face.advance(inputs);
        }
    }
    /// Normalized blade position (`0.0..=1.0`) from the active `panel2.cfg` `[Windscreen]` if present.
    pub fn wiper_position(&self) -> Option<f32> {
        let screen = self.face.as_ref()?.screens.first()?;
        Some((screen.state.position() as f32 / 100.0).clamp(0.0, 1.0))
    }
    pub fn draw(
        &mut self,
        ui: &mut Ui,
        folder: &Path,
        inputs: &Inputs<'_>,
        extent: [u32; 2],
        transform: [f64; 3],
        strict: bool,
    ) -> Result<bool> {
        if self.folder != folder || self.strict != strict {
            self.strict = strict;
            self.face = Face::load(&mut ui.pixels, folder, inputs, !strict)?;
            self.folder = folder.to_owned();
        }
        if let Some(face) = &mut self.face {
            face.draw(ui, *inputs, extent, transform);
            return Ok(face.gauges.iter().any(|g| {
                g.spec.kind == Instrument::Timetable && (!g.day.is_empty() || !g.night.is_empty())
            }));
        }
        Ok(false)
    }
}

struct Face {
    panel: Panel,
    background: [Option<Sprite>; 2],
    gauges: Vec<Gauge>,
    legacy_top: f64,
    time: Option<f64>,
    screens: Vec<Screen>,
    tables: HashMap<(PathBuf, [u8; 3]), Sprite>,
}
struct Gauge {
    spec: Element,
    program: FunctionScriptProgram,
    state: ScriptState,
    day: Vec<Sprite>,
    night: Vec<Sprite>,
    back: Option<Sprite>,
    cover: Option<Sprite>,
}
impl Gauge {
    fn tick(&mut self, mut host: Inputs<'_>, dt: f64) -> f64 {
        let value = self.program.evaluate(&mut host, &mut self.state, dt);
        self.spec
            .damping
            .as_mut()
            .map_or(value, |d| d.update(dt, value, dt > 0.))
    }
}
struct Images<'a> {
    files: AssetVfs,
    atlas: &'a mut Vec<u32>,
    cache: HashMap<(PathBuf, [u8; 3]), Sprite>,
}
impl Images<'_> {
    fn image(&mut self, name: &Option<String>, key: [u8; 3]) -> Option<Sprite> {
        let name = name.as_ref()?;
        let mut path = cab::resolve_asset(&self.files, name).ok()?.0;
        if !path.is_file()
            && name.starts_with("needle_")
            && Path::new(name).components().count() == 1
        {
            path = crate::ui::asset().join("Compatibility").join(name);
        }
        self.path(path, key)
    }
    fn path(&mut self, path: PathBuf, key: [u8; 3]) -> Option<Sprite> {
        cached_sprite(self.atlas, &mut self.cache, path, key)
    }
}
fn cached_sprite(
    atlas: &mut Vec<u32>,
    cache: &mut HashMap<(PathBuf, [u8; 3]), Sprite>,
    path: PathBuf,
    key: [u8; 3],
) -> Option<Sprite> {
    if let Some(&s) = cache.get(&(path.clone(), key)) {
        return Some(s);
    }
    let img = match load_texture(&path, Some(key)) {
        Ok(img) => img,
        Err(error) => {
            eprintln!("Skipping panel texture {}: {error}", path.display());
            return None;
        }
    };
    let sprite = Sprite {
        start: atlas.len() as u32,
        width: img.width,
        height: img.height,
    };
    atlas.extend(
        img.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes),
    );
    cache.insert((path, key), sprite);
    Some(sprite)
}
impl Images<'_> {
    fn frames(&mut self, elem: &Element, sprite: Option<Sprite>) -> Vec<Sprite> {
        let Some(s) = sprite else { return Vec::new() };
        let size = [s.width, s.height];
        (0..elem.frame_count(size))
            .filter_map(|i| {
                let [x, y, width, height] = elem.frame_clip(size, i)?;
                let mut start = s.start + y * s.width + x;
                if width != s.width {
                    let at = self.atlas.len() as u32;
                    for row in 0..height {
                        let row = start + s.width * row;
                        self.atlas
                            .extend_from_within(row as usize..(row + width) as usize);
                    }
                    start = at;
                }
                Some(Sprite {
                    start,
                    width,
                    height,
                })
            })
            .collect()
    }
}

impl Face {
    fn load(
        atlas: &mut Vec<u32>,
        folder: &Path,
        host: &Inputs<'_>,
        hacks: bool,
    ) -> Result<Option<Self>> {
        let files = AssetVfs::new(folder)?;
        let has = |name| {
            files
                .file(Path::new("."), name)
                .is_ok_and(|p| p.0.is_file())
        };
        let legacy = !has("panel2.cfg");
        if legacy && !has("panel.cfg") {
            return Ok(None);
        }
        let mut panel = cab::read_panel_cfg_with_hacks(folder, None, hacks)?;
        for warning in &panel.warnings {
            eprintln!("Panel {}: {warning}", folder.display());
        }
        let mut images = Images {
            files,
            atlas,
            cache: HashMap::new(),
        };
        let background =
            [&panel.day, &panel.night].map(|name| images.image(name, panel.transparent));
        let height = background[0].map_or(200, |s| s.height);
        panel.set_background_height(height);
        let legacy_top = if legacy { 440. - f64::from(height) } else { 0. };
        let train = host.train.map(|t| t.specification());
        let base = CabContext {
            cars: host.cars,
            driver: train.map_or(0, |t| t.cab.car.0),
            texture_width: 0,
            power_notches: host.power_limit as u16,
            brake_notches: host.brake_limit as u16,
            hold_brake: host.hold,
            air_brake: train.is_some_and(|t| {
                t.brake.system == openbve_formats::train::BrakeSystem::AutomaticAir
            }),
        };
        let mut gauges = Vec::new();
        for spec in std::mem::take(&mut panel.elements) {
            let day = images.image(&spec.day, spec.transparent);
            let night = images.image(&spec.night, spec.transparent);
            let context = CabContext {
                texture_width: day.map_or(0, |s| s.width),
                ..base
            };
            let program = match spec.program(context) {
                Ok(p) => p,
                Err(error) => {
                    eprintln!("Panel line {}: {error}", spec.line);
                    continue;
                }
            };
            let mut day = images.frames(&spec, day);
            if let Some(off) = images.image(&spec.off, spec.transparent) {
                day.truncate(1);
                day.push(off);
            }
            gauges.push(Gauge {
                day,
                night: images.frames(&spec, night),
                program,
                state: spec.script_state(),
                back: images.image(&spec.background, spec.transparent),
                cover: images.image(&spec.cover, spec.transparent),
                spec,
            });
        }
        gauges.sort_by_key(|g| g.spec.layer);
        let mut screens = std::mem::take(&mut panel.windscreens)
            .into_iter()
            .map(|cfg| Screen::load(cfg, &mut images))
            .collect::<Vec<_>>();
        screens.sort_by_key(|s| s.config.layer);
        Ok(Some(Self {
            panel,
            background,
            gauges,
            screens,
            tables: HashMap::new(),
            legacy_top,
            time: None,
        }))
    }
    fn advance(&mut self, host: Inputs<'_>) -> f64 {
        let dt = self
            .time
            .replace(host.time)
            .map_or(0., |t| (host.time - t).max(0.));
        for screen in &mut self.screens {
            screen.update(host, dt);
        }
        dt
    }
    fn draw(
        &mut self,
        ui: &mut Ui,
        host: Inputs<'_>,
        extent: [u32; 2],
        [dx, dy, magnification]: [f64; 3],
    ) {
        let scale = magnification * f64::from(extent[0].max(extent[1])) / self.panel.resolution;
        let dt = self.advance(host);
        let [cx, cy] = self.panel.center;
        let [w, h] = extent.map(f64::from);
        let at = |x: f64, y: f64| {
            [
                w * 0.5 + dx * h + (x - cx) * scale,
                h * 0.5 + dy * h + (y + self.legacy_top - cy) * scale,
            ]
        };
        let coord = |n: f64| n.round().clamp(-1e7, 1e7) as i32;
        let normal = |ui: &mut Ui, s: Sprite, p: [f64; 2], centered: bool, alpha: u8| {
            let [a, b] = [s.width, s.height].map(|n| f64::from(n) * scale);
            let [x, y] = p;
            let c = if centered { 0.5 } else { 0. };
            ui.batch.sprite(
                [x - c * a, y - c * b, a, b].map(coord),
                s,
                u32::from_le_bytes([255, 255, 255, alpha]),
            );
        };
        let night = (host.night * 255.).round() as u8;
        for (s, alpha) in self.background.into_iter().zip([255, night]) {
            if let Some(s) = s {
                normal(ui, s, at(0., 0.), false, alpha);
            }
        }
        for g in &self.gauges {
            let [x, y] = g.spec.location;
            if let Some(s) = g.back {
                normal(ui, s, at(x, y), true, 255);
            }
        }
        let host = Inputs {
            glass: self.screens.last().map(|s| &s.state),
            ..host
        };
        let mut screens = self.screens.iter().peekable();
        for g in &mut self.gauges {
            while let Some(screen) = screens.next_if(|s| s.config.layer <= g.spec.layer) {
                screen.draw(ui, at, scale, night);
            }
            let value = g.tick(host, dt);
            if !value.is_finite() {
                continue;
            }
            let spec = &g.spec;
            if spec.kind == Instrument::Timetable {
                // OpenBVE registers the element before station textures are
                // known. Keep the layer and the requested panel colour key.
                let [day, night] = host.table_paths.map(|path| {
                    cached_sprite(
                        &mut ui.pixels,
                        &mut self.tables,
                        path?.to_owned(),
                        spec.transparent,
                    )
                });
                g.day.clear();
                g.day.extend(day.or(night));
                g.night.clear();
                if day.is_some() {
                    g.night.extend(night);
                }
            }
            let [red, green, blue] = spec.color;
            if spec.kind == Instrument::DigitalGauge {
                let [x, y] = spec.location;
                led(
                    ui,
                    at(x, y),
                    spec.radius * scale,
                    spec.angles,
                    value,
                    u32::from_le_bytes([red, green, blue, 255]),
                );
                continue;
            }
            let frame = if matches!(spec.kind, Instrument::Needle | Instrument::LinearGauge) {
                0
            } else {
                let Ok(f) = usize::try_from(value.round_ties_even() as i64) else {
                    continue;
                };
                f
            };
            for (frames, alpha) in [(&g.day, 255), (&g.night, night)] {
                let Some(&s) = frames.get(frame) else {
                    continue;
                };
                if alpha == 0 {
                    continue;
                }
                if let Some([x, y]) = spec.atc_location(frame) {
                    normal(ui, s, at(x, y), true, alpha);
                    continue;
                }
                let quad = self.panel.project(
                    spec,
                    [s.width, s.height].map(f64::from),
                    [0.; 3],
                    self.panel.resolution,
                );
                let [a, b] = quad.size.map(|v| v * scale);
                let [ox, oy] = quad.relative_origin;
                let rect = [
                    w * 0.5 + quad.pivot[0] * scale - ox * a,
                    h * 0.5 - quad.pivot[1] * scale - oy * b,
                    a,
                    b,
                ]
                .map(coord);
                let tint = u32::from_le_bytes([red, green, blue, alpha]);
                match spec.kind {
                    Instrument::Needle => ui.batch.transformed(
                        rect,
                        s,
                        tint,
                        [ox as f32, oy as f32],
                        value as f32,
                        [0.; 2],
                    ),
                    Instrument::LinearGauge => ui.batch.transformed(
                        rect,
                        s,
                        tint,
                        [0.; 2],
                        0.,
                        spec.direction.map(|d| (d * value).rem_euclid(1.) as f32),
                    ),
                    _ => ui.batch.sprite(rect, s, tint),
                }
            }
        }
        for screen in screens {
            screen.draw(ui, at, scale, night);
        }
        for g in &self.gauges {
            let [x, y] = g.spec.location;
            if let Some(s) = g.cover {
                normal(ui, s, at(x, y), true, 255);
            }
        }
    }
}

/// AnimatedObject.cs LED vectors form a square shutter from the current
/// reading to the last angle. Split exactly where it crosses a corner.
fn led(
    ui: &mut Ui,
    [x, y]: [f64; 2],
    radius: f64,
    [first, last]: [f64; 2],
    value: f64,
    color: u32,
) {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    let direction = (last - first).signum();
    let mut a = value.clamp(first.min(last), first.max(last)) * direction;
    let end = last * direction;
    let screen = |x: f64, y: f64| [x, y].map(|v| v.round().clamp(-1e7, 1e7) as i32);
    let edge = |angle: f64| {
        let (s, c) = (angle * direction).sin_cos();
        let r = radius / s.abs().max(c.abs());
        screen(x - s * r, y + c * r)
    };
    let start = ((a + FRAC_PI_4) / FRAC_PI_2).floor();
    for i in 1..=5 {
        if a >= end {
            break;
        }
        let b = end.min((start + f64::from(i)) * FRAC_PI_2 - FRAC_PI_4);
        ui.batch
            .triangles(&[screen(x, y), edge(a), edge(b)], &[0, 1, 2], color);
        a = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use openbve_rhi::{AdapterPreference, BufferKind, Device, RhiError};
    fn verify_timetable<D: Device>(device: &D) -> Result<()> {
        let train = tempfile::tempdir()?;
        let folder = train.path();
        std::fs::write(
            folder.join("panel2.cfg"),
            "[This]\nResolution=128\nCenter=64,64\nDaytimeImage=lamp.png\n\
            [PilotLamp]\nLocation=21,10\nDaytimeImage=lamp.png\nLayer=4\n\
            [Timetable]\nLocation=20,10\nWidth=4\nHeight=2\nTransparentColor=#ff00ff\nLayer=3\n\
            [Windscreen]\nTopLeft=30,10\nBottomRight=32,10\nDropSize=2\nNumberOfDrops=1\n\
            DropLife=600\nDaytimeDrops=lamp.png\nNighttimeDrops=lamp.png\n\
            DaytimeFlakes=lamp.png\nNighttimeFlakes=snow.png\nLayer=2",
        )?;
        let day = folder.join("byday.png");
        let night = folder.join("bynight.png");
        image::save_buffer(
            &day,
            &[255, 0, 255, 255, 0, 0],
            2,
            1,
            image::ColorType::Rgb8,
        )?;
        image::save_buffer(
            &night,
            &[255, 0, 255, 0, 0, 255],
            2,
            1,
            image::ColorType::Rgb8,
        )?;
        image::save_buffer(
            folder.join("lamp.png"),
            &[0, 255, 0],
            1,
            1,
            image::ColorType::Rgb8,
        )?;
        image::save_buffer(
            folder.join("snow.png"),
            &[255, 255, 255],
            1,
            1,
            image::ColorType::Rgb8,
        )?;
        let mut ui = Ui::new()?;
        let mut gauges = Instruments::default();
        let mut host = Inputs::default();
        let size = [128; 2];
        for (time, open, light, expected, drop) in [
            (0., false, 0., 0xff000000, 0xff000000),
            (0.5, true, 0., 0xff0000ff, 0xff00ff00),
            (1., true, 1., 0xffff0000, 0xffffffff),
            (1.5, false, 1., 0xff000000, 0xff000000),
        ] {
            host.time = time;
            host.weather = if open { [0, 100] } else { [0, 0] };
            host.wiper_speed = if open { 0 } else { 2 };
            host.table_paths = if open {
                [Some(&day), Some(&night)]
            } else {
                [None; 2]
            };
            host.night = light;
            ui.begin(size);
            assert_eq!(
                gauges.draw(&mut ui, folder, &host, size, [0., 0., 1.], false)?,
                open
            );
            let mut words = ui.pixels.clone();
            words.extend(ui.batch.finish([0; 2], words.len() as u32, 0xff000000));
            words.push(0);
            let buffer = device.create_buffer(BufferKind::Storage, &words)?;
            let pixels = crate::ui::capture(device, &buffer, size, 0)?;
            let row = 10 * 128 + 20;
            assert_eq!(pixels[row], 0xff000000, "keyed texel");
            assert_eq!(pixels[row + 1], 0xff00ff00, "higher lamp layer");
            assert_eq!(
                pixels[row + 3 + 128],
                expected,
                "scaled day/night timetable"
            );
            assert_eq!(pixels[row + 4], 0xff000000, "right edge");
            assert_eq!(pixels[row + 10], drop, "day/night flake and wipe");
            assert_eq!(pixels[row + 12], 0xff000000, "drop size");
        }
        Ok(())
    }
    fn verify_dial<D: Device>(device: openbve_rhi::Result<D>) -> Result<()> {
        let device = match device {
            Err(RhiError::Unavailable(_))
                if std::env::var_os("OPENBVE_GPU_VALIDATION").is_none() =>
            {
                return Ok(());
            }
            result => result?,
        };
        let mut batch = openbve_render::ui::Batch::default();
        batch.begin([4, 4]);
        let sprite = Sprite {
            start: 0,
            width: 2,
            height: 1,
        };
        batch.transformed([0, 0, 2, 4], sprite, u32::MAX, [0.; 2], 0., [0.5, 0.]);
        batch.transformed(
            [1, 1, 4, 2],
            sprite,
            u32::MAX,
            [0.5; 2],
            std::f32::consts::FRAC_PI_2,
            [0.; 2],
        );
        let (red, green) = (0xff0000ff, 0xff00ff00);
        let mut words = vec![red, green];
        words.extend(batch.finish([0; 2], 2, 0xff000000));
        words.push(0);
        let buffer = device.create_buffer(BufferKind::Storage, &words)?;
        let result = crate::ui::capture(&device, &buffer, [4, 4], 0)?;
        assert_eq!(
            result,
            [
                green, red, red, red, green, red, red, red, green, red, green, green, green, red,
                green, green
            ]
        );
        verify_timetable(&device)
    }
    #[test]
    fn panel_needle_rotation_and_linear_shift_timetable_and_windscreen() -> Result<()> {
        #[cfg(windows)]
        let _gpu = crate::GPU_TEST
            .lock()
            .map_err(|_| anyhow::anyhow!("GPU test aborted"))?;
        let gpu = AdapterPreference::HardwareIndex(0);
        verify_dial(openbve_rhi::vulkan::VulkanDevice::new_with_validation(gpu))?;
        #[cfg(windows)]
        {
            verify_dial(openbve_rhi::dx12::Dx12Device::new_with_validation(gpu))?;
            verify_dial(openbve_rhi::dx11::Dx11Device::new_with_validation(gpu))?;
        }
        Ok(())
    }
    #[test]
    fn cab_plugin_selects_vertical_frames_and_masks_lamp() -> Result<()> {
        let train = tempfile::tempdir()?;
        let path = train.path();
        std::fs::write(
            path.join("panel2.cfg"),
            "[This]\nResolution=480\nCenter=240,220\nDaytimeImage=face.png\n[DigitalNumber]\nDaytimeImage=face.png\nLocation=100,35\nSubject=ats42\nInterval=1\n[PilotLamp]\nSubject=ats42\nDaytimeImage=face.png",
        )?;
        image::save_buffer(
            path.join("face.png"),
            &[0, 0, 255, 255, 0, 0],
            1,
            2,
            image::ColorType::Rgb8,
        )?;
        let mut ats = [0; 43];
        let mut pixels = Vec::new();
        let mut face = Face::load(&mut pixels, path, &Inputs::default(), true)?.context("panel")?;
        assert_eq!(pixels[0] >> 24, 0);
        for value in [0, 1, 2] {
            ats[42] = value;
            let host = Inputs {
                panel: Some(&ats),
                ..Default::default()
            };
            let frames = face
                .gauges
                .iter_mut()
                .map(|g| g.tick(host, 0.) as i32)
                .collect::<Vec<_>>();
            assert_eq!(frames, [value, if value == 1 { 0 } else { -1 }]);
            let strip = &face.gauges[0].day;
            assert_eq!(strip.len(), 2);
            assert_eq!(pixels[strip[1].start as usize], 0xff0000ff);
        }
        std::fs::write(path.join("panel.animated"), "")?;
        // The overlay decides from the resident geometry. An unusable
        // .animated file must not suppress working 2D gauges.
        let fallback = Face::load(&mut pixels, path, &Inputs::default(), true)?
            .context("missing panel2 fallback")?;
        assert_eq!(fallback.gauges.len(), 2);
        Ok(())
    }
}
