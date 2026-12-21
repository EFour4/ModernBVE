mod fonts;
mod scale;
use ab_glyph::{Font, FontArc, ScaleFont, point};
use anyhow::{Context, Result};
use openbve_render::ui::{Batch, Rect, Sprite};
use openbve_rhi::{BufferKind, CommandEncoder, Device, Queue, Shader};
pub use scale::{Scale, ScaleChoice};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

fn brand_image() -> image::ImageResult<image::RgbaImage> {
    image::load_from_memory(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/ModernBVE-128.png"
    )))
    .map(image::DynamicImage::into_rgba8)
}

#[test]
fn brand_has_transparent_corners_and_a_white_antialiased_frame() -> Result<()> {
    let img = brand_image()?;
    assert_eq!(img.dimensions(), (128, 128));
    for x in [0, 127] {
        for y in [0, 127] {
            assert_eq!(img[(x, y)][3], 0);
            assert_eq!(img[(x ^ 2, y ^ 2)][3], 0);
        }
    }
    assert_eq!(img[(64, 64)][3], 255);
    assert!(img.pixels().any(|p| (1..255).contains(&p[3])));
    assert!(
        img.pixels()
            .all(|p| p[3] == 255 || p.0[..3].iter().all(|c| *c > 235))
    );
    Ok(())
}

pub fn window_icon() -> Result<winit::window::Icon> {
    let img = brand_image()?;
    let (width, height) = img.dimensions();
    Ok(winit::window::Icon::from_rgba(
        img.into_raw(),
        width,
        height,
    )?)
}

pub fn install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned))
        .unwrap_or_default()
}

/// Shared by the menu and the saved-preferences loader. Discovery must not
/// load any vendor code before the user selects a graphics backend.
#[derive(Default)]
pub struct TemporalSupport {
    pub dlss: bool,
    pub rr: bool,
    pub fg: bool,
    pub fsr: bool,
    pub advanced: bool,
}
impl TemporalSupport {
    pub fn detect(base: &Path) -> Self {
        let dir = base.join("temporal");
        let has = |names: &[&str]| names.iter().all(|n| dir.join(n).is_file());
        let dll = dir.join("ModernBVETemporal.dll");
        let bridge = dll.is_file() && cfg!(windows);
        let stream = bridge && has(&["sl.interposer.dll", "sl.common.dll"]);
        let dlss = stream && has(&["sl.dlss.dll", "nvngx_dlss.dll"]);
        Self {
            dlss,
            rr: dlss && has(&["sl.dlss_d.dll", "nvngx_dlssd.dll"]),
            fg: stream
                && has(&[
                    "sl.dlss_g.dll",
                    "nvngx_dlssg.dll",
                    "sl.reflex.dll",
                    "sl.pcl.dll",
                ]),
            fsr: bridge && has(&["amd_fidelityfx_dx12.dll"]),
            advanced: bridge
                && std::fs::read(dll)
                    .is_ok_and(|bytes| bytes.windows(13).any(|w| w == b"temporalOpen2")),
        }
    }
}

fn assets_in(dir: &Path) -> PathBuf {
    let bundled = dir.join("assets");
    // Require Languages/ before overriding a Cargo target/ build tree so a partial
    // target/<profile>/assets/shaders-bin directory never shadows the reference assets.
    if bundled.join("Languages").is_dir() {
        return bundled;
    }
    if dir.ends_with("Contents/MacOS")
        && let Some(contents) = dir.parent()
    {
        return contents.join("Resources/assets");
    }
    // Cargo puts test binaries one level deeper in target/<profile>/deps.
    let profile = if dir.ends_with("deps") {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    if let Some(target) = profile.parent().filter(|p| p.ends_with("target"))
        && let Some(repo) = target.parent()
        && repo.join("Cargo.toml").is_file()
    {
        return repo.join("../reference/OpenBVE-master/assets");
    }
    if bundled.is_dir() {
        return bundled;
    }
    #[cfg(any(test, debug_assertions))]
    {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../reference/OpenBVE-master/assets")
    }
    #[cfg(not(any(test, debug_assertions)))]
    bundled
}

pub fn asset() -> PathBuf {
    assets_in(&install_dir())
}

pub fn settings() -> PathBuf {
    #[cfg(not(windows))]
    if let Some(base) = user_config() {
        return base.join("ModernBVE/Settings");
    }
    install_dir().join("Settings")
}

pub fn user_config() -> Option<PathBuf> {
    let absolute = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        absolute("APPDATA")
    } else if cfg!(target_os = "macos") {
        Some(absolute("HOME")?.join("Library/Application Support"))
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| Some(absolute("HOME")?.join(".config")))
    }
}

#[test]
fn bundle_assets_are_resolved_relative_to_the_macos_executable() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("ModernBVE.app/Contents");
    let dir = root.join("MacOS");
    let resources = root.join("Resources/assets");
    std::fs::create_dir_all(&resources)?;
    assert_eq!(assets_in(&dir), resources);
    Ok(())
}

#[test]
fn portable_layout_uses_the_executable_directory() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join("Portable install");
    let assets = dir.join("assets");
    let worker = dir.join("worker");
    std::fs::create_dir_all(&assets)?;
    std::fs::create_dir(&worker)?;
    let exe = dir.join("ModernBVE.exe");
    let name = "openbve-plugin-worker.exe";
    std::fs::write(worker.join(name), [])?;
    std::fs::write(worker.join("OpenBveApi.dll"), [])?;
    assert_eq!(assets_in(&dir), assets);
    assert_eq!(
        openbve_plugin_host::worker_for(&exe),
        Some(worker.join(name))
    );
    std::fs::write(dir.join(name), [])?;
    assert_eq!(
        openbve_plugin_host::worker_for(&exe),
        Some(worker.join(name))
    );
    std::fs::write(dir.join("OpenBveApi.dll"), [])?;
    assert_eq!(openbve_plugin_host::worker_for(&exe), Some(dir.join(name)));
    Ok(())
}

#[test]
fn partial_shaders_bin_dir_in_target_does_not_shadow_reference_assets() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("openbve-rs");
    let release = repo.join("target/release");
    std::fs::create_dir_all(release.join("assets/shaders-bin"))?;
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\n")?;
    assert_eq!(
        assets_in(&release),
        repo.join("../reference/OpenBVE-master/assets")
    );
    // Once Languages/ exists (e.g. a real packaged layout), bundled assets win.
    std::fs::create_dir_all(release.join("assets/Languages"))?;
    assert_eq!(assets_in(&release), release.join("assets"));
    Ok(())
}
pub use openbve_rhi::desktop::controller_states as gamepads;
pub fn options() -> Result<openbve_formats::interface::Options> {
    let p = settings().join("options.cfg");
    let options = if p.is_file() {
        openbve_formats::interface::Options::read(&p)?
    } else {
        Default::default()
    };
    #[cfg(not(windows))]
    let options = {
        let mut portable = options;
        portable.set("display", "Graphics Backend", "Vulkan 1.3")?;
        portable
    };
    let mut options = options;
    options.canonical_filtering()?;
    Ok(options)
}
/// Append ModernBVE dual-beam headlight bindings (`Shift+L`, `Shift+K`) if not already
/// bound, keeping OpenBVE's `K` (`BLOWERS`) and `Ctrl+Shift+L` (`ACCESSIBILITY_NEXT_LIMIT`) intact.
pub fn ensure_modern_control_defaults(controls: &mut openbve_formats::interface::Controls) {
    use openbve_formats::interface::{Binding, ControlInput};
    for (cmd, key, modifiers) in [
        ("HEADLIGHT_TOGGLE", "L", 1i32),
        ("HEADLIGHT_BEAM", "K", 1i32),
    ] {
        let has_cmd = controls
            .bindings
            .iter()
            .any(|b| b.command.eq_ignore_ascii_case(cmd));
        let key_taken = controls.bindings.iter().any(|b| {
            matches!(
                &b.input,
                ControlInput::Keyboard { key: k, modifiers: m }
                if *m == modifiers && k.eq_ignore_ascii_case(key)
            )
        });
        if !has_cmd && !key_taken {
            controls.bindings.push(Binding {
                command: cmd.into(),
                option: 0,
                input: ControlInput::Keyboard {
                    key: key.into(),
                    modifiers,
                },
            });
        }
    }
}

pub fn controls() -> Result<openbve_formats::interface::Controls> {
    let mut p = settings().join("Default.controls");
    if !p.is_file() {
        p = asset().join("Controls/Default.controls");
    }
    let mut loaded = openbve_formats::interface::Controls::read(&p)?;
    ensure_modern_control_defaults(&mut loaded);
    Ok(loaded)
}
#[derive(Clone, Copy)]
struct Glyph {
    sprite: Sprite,
    bearing: [i32; 2],
    advance: f32,
}
// Two panels can each append one 960 x 640 thumbnail per frame. Recycling
// before the next frame keeps at most seven thumbnails (16.4 MiB) in use.
const PREVIEW_LIMIT: usize = 6;
pub struct Ui {
    pub scale: Scale,
    pub batch: Batch,
    pub pixels: Vec<u32>,
    fonts: &'static [FontArc],
    glyphs: HashMap<(char, i32, bool), Glyph>,
    images: HashMap<PathBuf, Option<Sprite>>,
    previews: Vec<(Weak<image::RgbaImage>, Sprite)>,
}
fn tint(c: u32, alpha: u8) -> u32 {
    (c << 8 | u32::from(alpha)).swap_bytes()
}
impl Ui {
    pub fn new() -> Result<Self> {
        let fonts = fonts::load();
        anyhow::ensure!(
            !fonts.is_empty(),
            "No usable UI fonts. Install a system sans-serif font or set MODERNBVE_FONT to a TrueType file."
        );
        Ok(Self {
            scale: Scale::ONE,
            batch: Default::default(),
            pixels: vec![],
            fonts,
            glyphs: HashMap::new(),
            images: HashMap::new(),
            previews: Vec::new(),
        })
    }
    pub fn begin(&mut self, size: [u32; 2]) {
        self.scale = Scale::ONE;
        self.batch.begin(size);
    }
    pub fn push(&mut self, r: Rect) {
        self.batch.push(self.scale.rect(r))
    }
    pub fn pop(&mut self) {
        self.batch.pop()
    }
    pub fn sprite(&mut self, r: Rect, s: Sprite, color: u32) {
        self.batch.sprite(self.scale.rect(r), s, color)
    }
    pub fn fill(&mut self, r: Rect, c: u32, a: u8) {
        self.sprite(r, Sprite::default(), tint(c, a))
    }
    pub fn rect(&mut self, r: Rect, c: u32) {
        self.fill(r, c, 255)
    }
    pub fn rounded_button(&mut self, r: Rect, fill: u32, edge: u32) {
        let [x, y, w, h] = self.scale.rect(r);
        let radius = self.scale.physical(6).min(w / 4).min(h / 4);
        let stroke = self.scale.physical(1).max(1);
        self.batch
            .rounded_rect([x, y, w, h], radius, tint(edge, 255));
        self.batch.rounded_rect(
            [x + stroke, y + stroke, w - stroke * 2, h - stroke * 2],
            radius - stroke,
            tint(fill, 255),
        );
    }
    pub fn border(&mut self, [x, y, w, h]: Rect, c: u32) {
        for r in [
            [x, y, w, 1],
            [x, y + h - 1, w, 1],
            [x, y, 1, h],
            [x + w - 1, y, 1, h],
        ] {
            self.rect(r, c)
        }
    }
    pub fn brand(&mut self, x: i32, y: i32, size: i32) {
        let key = Path::new("ModernBVE.png");
        let sprite = if let Some(s) = self.images.get(key) {
            *s
        } else {
            let s = brand_image().ok().map(|image| self.store(&image));
            self.images.insert(key.to_owned(), s);
            s
        };
        if let Some(s) = sprite {
            self.sprite([x, y, size, size], s, u32::MAX);
        }
    }
    pub fn line(&mut self, a: [i32; 2], b: [i32; 2], c: u32) {
        let (x, y) = if (a[0] - b[0]).abs() > (a[1] - b[1]).abs() {
            (0, 1)
        } else {
            (1, 0)
        };
        self.batch.triangles(
            &[a, b, [a[0] + x, a[1] + y], [b[0] + x, b[1] + y]]
                .map(|p| p.map(|v| self.scale.physical(v))),
            &[0, 1, 2, 1, 3, 2],
            tint(c, 255),
        )
    }
    fn glyph(&mut self, ch: char, size: i32, bold: bool) -> Glyph {
        let units = self.scale.physical(size * 64);
        let size = units as f32 / 64.;
        let key = (ch, units, bold);
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
        }
        let font = self
            .fonts
            .iter()
            .skip(usize::from(bold))
            .find(|f| f.glyph_id(ch).0 != 0)
            .unwrap_or(&self.fonts[0]);
        let scale = font.pt_to_px_scale(size * 0.75).unwrap_or(size.into());
        let f = font.as_scaled(scale);
        let mut glyph = f.scaled_glyph(ch);
        glyph.position = point(0., f.ascent().round());
        let mut g = Glyph {
            sprite: Sprite::default(),
            bearing: [0, 0],
            advance: f.h_advance(glyph.id),
        };
        if let Some(out) = f.outline_glyph(glyph) {
            let bounds = out.px_bounds();
            let sprite = Sprite {
                start: self.pixels.len() as u32,
                width: bounds.width() as u32,
                height: bounds.height() as u32,
            };
            self.pixels
                .resize((sprite.start + sprite.width * sprite.height) as usize, 0);
            out.draw(|x, y, v| {
                self.pixels[(sprite.start + y * sprite.width + x) as usize] =
                    0xffffff | (((v * 255.).round() as u32) << 24)
            });
            g.sprite = sprite;
            g.bearing = [bounds.min.x as i32, bounds.min.y as i32];
        }
        self.glyphs.insert(key, g);
        g
    }
    pub fn width(&mut self, s: &str, size: i32, bold: bool) -> i32 {
        (s.chars()
            .map(|c| self.glyph(c, size, bold).advance)
            .sum::<f32>()
            / self.scale.factor())
        .round() as i32
    }
    /// Logical caret positions and UTF-8 byte offsets. Round each prefix once,
    /// exactly as width() does, to avoid click drift on long paths.
    pub fn text_stops(
        &mut self,
        origin: i32,
        s: &str,
        size: i32,
        bold: bool,
    ) -> impl Iterator<Item = (i32, usize)> {
        let mut advance = 0.;
        std::iter::once((origin, 0)).chain(s.char_indices().map(move |(pos, c)| {
            advance += self.glyph(c, size, bold).advance;
            let x = origin + (advance / self.scale.factor()).round() as i32;
            (x, pos + c.len_utf8())
        }))
    }
    pub fn text(&mut self, x: i32, y: i32, s: &str, size: i32, bold: bool, color: u32) -> i32 {
        self.faded_text([x, y], s, size, bold, color, 255)
    }
    pub fn faded_text(
        &mut self,
        [x, y]: [i32; 2],
        s: &str,
        size: i32,
        bold: bool,
        color: u32,
        alpha: u8,
    ) -> i32 {
        let [x, y] = [x, y].map(|n| self.scale.physical(n));
        let mut off = 0f32;
        for c in s.chars() {
            let g = self.glyph(c, size, bold);
            self.batch.sprite(
                [
                    x + off.round() as i32 + g.bearing[0],
                    y + g.bearing[1],
                    g.sprite.width as i32,
                    g.sprite.height as i32,
                ],
                g.sprite,
                tint(color, alpha),
            );
            off += g.advance;
        }
        (off / self.scale.factor()).round() as i32
    }
    pub fn bitmap(&mut self, path: &Path) -> Option<Sprite> {
        if let Some(s) = self.images.get(path) {
            return *s;
        }
        let s = image::open(path)
            .ok()
            .map(|img| self.store(&img.into_rgba8()));
        self.images.insert(path.to_owned(), s);
        s
    }
    fn store(&mut self, img: &image::RgbaImage) -> Sprite {
        let s = Sprite {
            start: self.pixels.len() as u32,
            width: img.width(),
            height: img.height(),
        };
        self.pixels
            .extend(img.pixels().map(|p| u32::from_le_bytes(p.0)));
        s
    }
    pub fn image(&mut self, path: &Path, r: Rect) {
        if let Some(s) = self.bitmap(path) {
            self.sprite(r, s, u32::MAX);
        }
    }
    /// Only between launcher frames. Sprites and glyphs share one append-only
    /// atlas, so every offset and the caller's upload cursor must reset together.
    pub fn reset_previews_if_full(&mut self) -> bool {
        if self.previews.len() < PREVIEW_LIMIT {
            return false;
        }
        self.previews.clear();
        self.images.clear();
        self.glyphs.clear();
        self.pixels.clear();
        true
    }
    pub fn rgba(&mut self, img: &Arc<image::RgbaImage>, r: Rect) {
        // The worker hands off immutable thumbnails. A weak identity avoids
        // hashing every pixel on redraw without holding old pixel data alive.
        let key = Arc::downgrade(img);
        let sprite = if let Some((_, s)) = self.previews.iter().find(|(id, _)| id.ptr_eq(&key)) {
            *s
        } else {
            let s = self.store(img);
            self.previews.push((key, s));
            s
        };
        self.sprite(r, sprite, u32::MAX);
    }
}

#[test]
fn previews_reuse_pixels_and_reset_all_atlas_offsets_between_frames() -> Result<()> {
    let mut ui = Ui::new()?;
    let pinned = Arc::new(image::RgbaImage::from_pixel(1, 1, image::Rgba([88; 4])));
    let rect = [0, 0, 1, 1];
    let mut resets = 0;
    for i in 0..PREVIEW_LIMIT * 3 {
        if ui.reset_previews_if_full() {
            resets += 1;
            assert!(ui.glyphs.is_empty() && ui.images.is_empty() && ui.pixels.is_empty());
        }
        ui.begin([160, 160]);
        ui.brand(0, 0, 128);
        ui.text(0, 0, "A", 12, false, 0);
        assert!(!ui.images.is_empty() && !ui.glyphs.is_empty());
        ui.rgba(&pinned, rect);
        let len = ui.pixels.len();
        ui.rgba(&pinned, rect);
        assert_eq!(ui.pixels.len(), len);
        let pixel = [i as u8; 4];
        let next = Arc::new(image::RgbaImage::from_pixel(1, 1, image::Rgba(pixel)));
        ui.rgba(&next, rect);
        assert_eq!(ui.pixels.get(len), Some(&u32::from_le_bytes(pixel)));
        assert!(ui.previews.len() <= PREVIEW_LIMIT + 1);
    }
    assert!(resets >= 3);
    Ok(())
}

/// Run the swapchain compositor as a compute entry point for PNG verification.
pub fn capture<D: Device>(
    device: &D,
    buffer: &D::Buffer,
    [w, h]: [u32; 2],
    offset: u32,
) -> Result<Vec<u32>> {
    let src = format!(
        "{}\n@compute @workgroup_size(8,8) fn capture(@builtin(global_invocation_id) id:vec3u) {{if id.x<{w}u && id.y<{h}u {{data[id.y*{w}u+id.x]=compose(id.xy);}}}}",
        include_str!("desktop/compose.wgsl").replace("storage,read", "storage,read_write")
    );
    let pipe = device.create_compute_pipeline(Shader::new(&src, "capture"))?;
    let mut enc = device.create_encoder();
    use openbve_rhi::Buffer;
    let words = buffer.size_bytes() / 4;
    let target = device.create_buffer(BufferKind::Storage, &vec![0; (w * h + words) as usize])?;
    enc.copy_words(buffer, 0, &target, w * h, words - 1)?;
    let tail = device.create_buffer(BufferKind::Storage, &[offset + w * h])?;
    enc.copy_words(&tail, 0, &target, w * h + words - 1, 1)?;
    enc.dispatch(&pipe, &target, [w.div_ceil(8), h.div_ceil(8), 1])?;
    device.queue().submit(enc)?;
    let data = device.queue().read_buffer(&target)?;
    Ok(data
        .get(..(w * h) as usize)
        .context("short image")?
        .to_vec())
}

#[test]
fn path_caret_stops_match_prefix_widths_at_fractional_dpi() -> Result<()> {
    let mut ui = Ui::new()?;
    let text = "LegacyContent/Railway/Route/東鐵線/2024 時刻表.csv";
    for percent in [75, 100, 125, 175, 300] {
        ui.scale = ScaleChoice::Percent(percent).resolve(1.);
        let stops: Vec<_> = ui.text_stops(-42, text, 12, false).collect();
        assert_eq!(stops.len(), text.chars().count() + 1);
        for (x, pos) in stops {
            assert!(text.is_char_boundary(pos));
            assert_eq!(x, -42 + ui.width(&text[..pos], 12, false));
        }
    }
    Ok(())
}

#[test]
fn ui_instances_share_fonts_but_rasterize_glyphs_independently() -> Result<()> {
    let mut launcher = Ui::new()?;
    let hud = Ui::new()?;
    assert!(std::ptr::eq(launcher.fonts, hud.fonts));
    assert!(launcher.width("ModernBVE", 14, false) > 0);
    assert!(!launcher.pixels.is_empty());
    assert!(hud.pixels.is_empty() && hud.glyphs.is_empty());
    Ok(())
}

#[test]
fn no_fallback_boxes_in_test_languages() -> Result<()> {
    let ui = Ui::new()?;
    for c in "Route 東鐵線香港 日本語 駅".chars() {
        anyhow::ensure!(
            ui.fonts.iter().any(|f| f.glyph_id(c).0 != 0),
            "missing glyph for {c}"
        );
    }
    Ok(())
}

/// formMain.Start.LoadCompatibilitySignalSets discovers titles, not filenames.
/// Only paths discovered under the installation tree may be used by the renderer.
pub fn signal_sets() -> &'static [(String, PathBuf)] {
    static SETS: std::sync::OnceLock<Vec<(String, PathBuf)>> = std::sync::OnceLock::new();
    SETS.get_or_init(|| {
        let mut sets = std::fs::read_dir(asset().join("Compatibility/Signals"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("xml"))
            })
            .filter_map(|path| {
                let data = openbve_formats::route::read_compatibility_signals(&path).ok()?;
                (!data.name.is_empty() && !data.heads.is_empty()).then_some((data.name, path))
            })
            .collect::<Vec<_>>();
        sets.sort();
        sets.dedup_by(|a, b| a.0 == b.0);
        sets
    })
}
