// Native option keys and invariant enum values stay separate from translated text.
use super::*;
mod devices;
mod impact;
pub(super) use devices::Devices;

pub(super) fn language(code: &str) -> Result<Language> {
    anyhow::ensure!(
        code.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
        "Invalid language code"
    );
    Ok(Language::read(
        &asset().join("Languages").join(format!("{code}.xlf")),
    )?)
}

#[derive(Clone, Copy)]
struct Text([&'static str; 3]);
impl Text {
    fn get(self, lang: &Language) -> &'static str {
        self.0[match lang.code.as_str() {
            "zh-TW" | "zh-HK" => 1,
            "ja-JP" => 2,
            _ => 0,
        }]
    }
}
pub(super) fn term<'a>(lang: &Language, key: &'a str) -> &'a str {
    sidebar(lang, key).unwrap_or(key)
}
pub(super) fn sidebar(lang: &Language, key: &str) -> Option<&'static str> {
    include_str!("terms.txt").lines().find_map(|line| {
        let (id, text) = line.split_once(';')?;
        if !key.eq_ignore_ascii_case(id) {
            return None;
        }
        text.split(';').nth(match lang.code.as_str() {
            "zh-HK" | "zh-TW" => 1,
            "ja-JP" => 2,
            _ => 0,
        })
    })
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Check,
    Radio,
    Spin,
    Slide,
    Combo,
    Folder,
    Action,
}
#[derive(Clone, Copy)]
struct Range {
    min: f64,
    max: f64,
    step: f64,
    default: &'static str,
}
impl Range {
    fn adjust(self, v: f64) -> String {
        let value = ((v / self.step).round() * self.step).clamp(self.min, self.max);
        format!("{value:.6}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}
pub(super) struct Setting {
    pub(super) tab: usize,
    col: usize,
    group: Text,
    pub(super) section: &'static str,
    pub(super) key: &'static str,
    caption: Text,
    impact: ([usize; 3], Text),
    kind: Kind,
    range: Range,
    pub(super) choices: Vec<String>,
}
impl Setting {
    #[cfg(test)]
    pub(super) fn test_values(&self) -> Vec<String> {
        match self.kind {
            Kind::Spin | Kind::Slide => vec![
                self.range.adjust(self.range.min),
                self.range.adjust(self.range.max),
            ],
            Kind::Folder => vec!["content with spaces/屯門".into()],
            _ if self.key == "code" => vec!["zh-HK".into(), "ja-JP".into()],
            _ => self.choices.clone(),
        }
    }
    fn value<'a>(&'a self, o: &'a Options) -> &'a str {
        if self.key == "uiscalefactor" {
            return o.get("display", "uiScalePercent").unwrap_or("auto");
        }
        if self.key == "hudSize" {
            return match o.get("interface", "folder") {
                Some("Slim") => "0",
                Some("Large") => "2",
                _ => "1",
            };
        }
        if self.key == "Graphics Mode" && o.get("quality", "Ray Tracing") == Some("Path") {
            return "Path Traced";
        }
        o.get(self.section, self.key)
            .or_else(|| self.choices.first().map(String::as_str))
            .unwrap_or(self.range.default)
    }
    fn name(&self, lang: &Language, val: &str) -> String {
        let t = |v| term(lang, v);
        match self.key {
            "code" => {
                if val == lang.code {
                    lang.name.clone()
                } else {
                    language(val).map_or_else(|_| val.to_string(), |l| l.name)
                }
            }
            "raildrivermph" => t(if val == "true" { "MPH" } else { "KPH" }).into(),
            "xObject" | "objObject" => {
                if val == "0" {
                    t("Original").into()
                } else if val == "1" && self.key == "xObject" {
                    "NewXParser".into()
                } else {
                    "Assimp".into()
                }
            }
            "uiscalefactor" if val != "auto" => format!("{val}%"),
            "dlssPreset" if val == "auto" => t("recommended").into(),
            "multiplier" => format!("{val}×"),
            "fpslimit" if val == "0" => t("Unlimited").into(),
            "windowWidth" | "windowHeight" | "fullscreenWidth" | "fullscreenHeight"
            | "VRAM Budget"
                if val == "0" =>
            {
                t("Auto").into()
            }
            "hudSize" => t(match val {
                "0" => "Small",
                "2" => "Large",
                _ => "Normal",
            })
            .into(),
            "transparencyMode" => t(match val {
                "0" => "Sharp",
                "2" => "Smooth",
                _ => "Normal",
            })
            .into(),
            "shadowstrength" | "joystickAxisthreshold" | "sharpness" | "roughness" => {
                format!("{:.0}%", val.parse::<f64>().unwrap_or_default() * 100.)
            }
            "sky" if val == "route" => t("skyRoute").into(),
            "weather" if val == "route" => t("weatherRoute").into(),
            "headlight" => t(match val {
                "high" => "headlightHigh",
                "off" => "off",
                _ => "headlightLow",
            })
            .into(),
            "D" | "E" | "F" => val.into(),
            _ => t(val).into(),
        }
    }
}
fn files(dir: &str, suffix: &str) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(asset().join(dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if suffix.is_empty() {
                return p
                    .join("interface.cfg")
                    .is_file()
                    .then(|| e.file_name().to_string_lossy().into_owned());
            }
            if !p.extension()?.eq_ignore_ascii_case(suffix) {
                return None;
            }
            Some(if suffix == "xlf" {
                p.file_stem()?.to_str()?.to_string()
            } else {
                e.file_name().to_string_lossy().into_owned()
            })
        })
        .collect();
    names.sort_by_key(|s| {
        (
            !matches!(s.as_str(), "Default" | "en-US" | "nk.png"),
            s.to_lowercase(),
        )
    });
    names
}
pub(super) fn fields() -> Result<Vec<Setting>> {
    let mut out = Vec::new();
    let (mut tab, mut col, mut group) = (0, 0, Text([""; 3]));
    for line in include_str!("options.txt")
        .lines()
        .filter(|l| !l.starts_with('#'))
    {
        let mut parts = line.split(';');
        let id = parts.next().context("field")?;
        let header = id.starts_with('@');
        let spec = if header {
            ""
        } else {
            parts.next().context("control")?
        };
        let text = Text([
            parts.next().context("en")?,
            parts.next().context("zh")?,
            parts.next().context("ja")?,
        ]);
        if header {
            let code = id[1..].parse::<usize>()?;
            (tab, col, group) = (code / 10, code % 10, text);
            continue;
        }
        let (section, key) = id.split_once('.').context("section.key")?;
        let mut range = Range {
            min: 0.,
            max: 1.,
            step: 1.,
            default: "",
        };
        let (kind, choices) = match spec {
            "+" | "-" => (
                Kind::Check,
                if spec == "+" {
                    vec!["true".into(), "false".into()]
                } else {
                    vec!["false".into(), "true".into()]
                },
            ),
            "lang" => (Kind::Combo, files("Languages", "xlf")),
            "skins" => (Kind::Combo, files("In-game", "")),
            "cursors" => (Kind::Combo, files("Cursors", "png")),
            "action" => (Kind::Action, Vec::new()),
            "folder" => (Kind::Folder, Vec::new()),
            _ if spec.contains(':') => {
                let mut n = spec[1..].split(':');
                range = Range {
                    min: n.next().context("min")?.parse()?,
                    max: n.next().context("max")?.parse()?,
                    step: n.next().context("step")?.parse()?,
                    default: n.next().context("default")?,
                };
                (
                    if spec.starts_with('s') {
                        Kind::Slide
                    } else {
                        Kind::Spin
                    },
                    Vec::new(),
                )
            }
            _ => (
                if key == "mode" {
                    Kind::Radio
                } else {
                    Kind::Combo
                },
                spec.split('|').map(String::from).collect(),
            ),
        };
        out.push(Setting {
            impact: impact::description(key)
                .with_context(|| format!("missing performance description for {key}"))?,
            tab,
            col,
            group,
            section,
            key,
            caption: text,
            kind,
            range,
            choices,
        });
    }
    Ok(out)
}

impl Form {
    pub fn options_preview(&mut self, tab: usize) {
        self.page = 3;
        self.options_tab = tab;
    }
    pub(super) fn select_setting(&mut self, index: usize, val: &str) -> Result<()> {
        self.inspect = Some(index);
        if self.fields[index].key == "autoUpdate" || self.fields[index].section == "cache" {
            let f = &self.fields[index];
            self.options.set(f.section, f.key, val)?;
            return Ok(());
        }
        self.options.set("quality", "preset", "Custom")?;
        let f = &self.fields[index];
        let o = &mut self.options;
        let k = f.key;
        if k == "code" {
            self.lang = language(val)?;
        }
        if k == "uiscalefactor" {
            let legacy = (val.parse::<u16>().unwrap_or(100) + 50) / 100;
            o.set("display", "uiScalePercent", val)?;
            o.set("display", k, &legacy.to_string())?;
            return Ok(());
        }
        if k == "hudSize" {
            return Ok(o.set(
                "interface",
                "folder",
                match val {
                    "0" => "Slim",
                    "2" => "Large",
                    _ => "Default",
                },
            )?);
        }
        if k == "Graphics Mode" {
            let rt = match val {
                "Classic" | "Enhanced" => "Off",
                "Ray Traced" => "On",
                "Path Traced" => "Path",
                _ => "Auto",
            };
            o.set("quality", "Ray Tracing", rt)?;
            if rt == "Off" {
                clear_rr(o)?;
            }
            if matches!(rt, "On" | "Path")
                && o.get("display", "Graphics Backend") == Some("DirectX 11")
            {
                o.set("display", "Graphics Backend", "DirectX 12")?;
            }
            if val == "Path Traced" {
                o.set("quality", "rtgi", "multi")?;
            }
        }
        o.set(
            f.section,
            k,
            if k == "Graphics Mode" && val == "Path Traced" {
                "Ray Traced"
            } else {
                val
            },
        )?;
        if k == "frameGeneration" && val != "dlss" {
            o.set("quality", "multiplier", "2")?;
        }
        match k {
            "GPU Adapter" => crate::hardware::cache_choices(o, None),
            "Graphics Backend" if val != "DirectX 12" => {
                clear_rr(o)?;
                if val == "DirectX 11" || o.get("quality", "upscaler") != Some("fsr3") {
                    o.set("quality", "upscaler", "native")?;
                }
                o.set("quality", "frameGeneration", "off")?;
                if val == "DirectX 11" {
                    o.set("quality", "Ray Tracing", "Off")?;
                    o.set("quality", "Graphics Mode", "Enhanced")?;
                }
            }
            "upscaler" | "frameGeneration" => {
                let up = o.get("quality", "upscaler").unwrap_or("native");
                let fg = o.get("quality", "frameGeneration").unwrap_or("off");
                if openbve_rhi::TemporalOptions::parse(up, fg).is_err() {
                    if k == "upscaler" {
                        o.set("quality", "frameGeneration", "off")?
                    } else {
                        o.set("quality", "upscaler", "native")?
                    }
                }
                if o.get("quality", "upscaler") != Some("dlss4") {
                    clear_rr(o)?;
                }
            }
            "rayReconstruction" | "denoiser" => {
                let rr = matches!(val, "true" | "rr");
                o.set(
                    "quality",
                    "rayReconstruction",
                    if rr { "true" } else { "false" },
                )?;
                if rr {
                    o.set("display", "Graphics Backend", "DirectX 12")?;
                    o.set("quality", "upscaler", "dlss4")?;
                    o.set("quality", "denoiser", "rr")?;
                    if o.get("quality", "frameGeneration") == Some("fsr3") {
                        o.set("quality", "frameGeneration", "off")?;
                    }
                    if o.get("quality", "Ray Tracing") != Some("Path") {
                        o.set("quality", "Graphics Mode", "Ray Traced")?;
                        o.set("quality", "Ray Tracing", "On")?;
                    }
                } else if k == "rayReconstruction" {
                    clear_rr(o)?;
                }
            }
            "anisotropicFilteringLevel" => {
                o.set("quality", "interpolation", "AnisotropicFiltering")?
            }
            _ => {}
        }
        Ok(())
    }
    pub(super) fn setting_input(&mut self, index: usize, delta: i32) -> Result<()> {
        let field = &self.fields[index];
        let v = field.value(&self.options);
        let val = match field.kind {
            Kind::Check => (v != "true").to_string(),
            Kind::Spin | Kind::Slide => field
                .range
                .adjust(v.parse::<f64>().unwrap_or_default() + f64::from(delta) * field.range.step),
            Kind::Combo => {
                self.popup = Some(Hit::Setting(index));
                return Ok(());
            }
            Kind::Radio => field.choices[delta.clamp(0, 1) as usize].clone(),
            Kind::Folder => {
                self.commit_folder_edit();
                self.spawn_option_folder_dialog(index);
                return Ok(());
            }
            Kind::Action => {
                if field.key == "clearCache" {
                    let _ = openbve_rhi::cache::clear()?;
                    openbve_formats::derived_cache::clear_global_index();
                    openbve_formats::derived_cache::reset_global_stats();
                    self.cache_usage = Some((std::time::Instant::now(), 0));
                    return Ok(());
                }
                return devices::launch(field.key);
            }
        };
        self.select_setting(index, &val)
    }
    pub(super) fn slide(&mut self, index: usize, x: i32, w: i32) {
        let q = self.fields[index].range;
        let t = (f64::from(self.widgets.pointer[0] - x) / f64::from(w)).clamp(0., 1.);
        if let Err(e) = self.select_setting(index, &q.adjust(q.min + t * (q.max - q.min))) {
            self.status = e.to_string();
        }
    }

    fn cache_usage_bytes(&mut self) -> u64 {
        let now = std::time::Instant::now();
        if let Some((at, bytes)) = self.cache_usage
            && now.duration_since(at) < std::time::Duration::from_secs(2)
        {
            return bytes;
        }
        let bytes = openbve_rhi::cache::disk_usage().map_or(0, |u| u.total_bytes());
        self.cache_usage = Some((now, bytes));
        bytes
    }
    pub(super) fn options_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let cache_bytes = if self.options_tab == 3 {
            self.cache_usage_bytes()
        } else {
            0
        };
        self.bar(ui, w);
        let hw = self.capabilities();
        let h = h - 60;
        let lang = &self.lang;
        self.widgets.tabs(
            ui,
            [162, 65, w - 164, h - 68],
            &["tab0", "tab1", "tab2", "tab3", "tab4"].map(|k| term(lang, k)),
            self.options_tab,
            Hit::OptionsTab,
        );
        let mut popup = None;
        let mut tip = None;
        let bg = SECTIONS[3].3;
        ui.rect([163, 88, w - 167, h - 92], bg);
        let columns = if self.options_tab == 2 { 1 } else { 2 };
        let width = (w - 174) / columns - 4;
        let mut end = 0;
        for col in 0..columns {
            let x = 168 + col * (width + 6);
            let mut y = 93;
            let items: Vec<_> = self
                .fields
                .iter()
                .enumerate()
                .filter(|(_, f)| {
                    f.tab == self.options_tab
                        && f.col == col as usize
                        && crate::hardware::visible(hw, f.key, "")
                })
                .collect();
            let groups = items.chunk_by(|a, b| a.1.group.0 == b.1.group.0).count() as i32;
            let row = ((h - y - 6 - 26 * groups) / (items.len() as i32).max(1))
                .clamp(15, if columns == 1 { 36 } else { 28 });
            for rows in items.chunk_by(|a, b| a.1.group.0 == b.1.group.0) {
                group(
                    ui,
                    [x, y, width, 22 + rows.len() as i32 * row],
                    rows[0].1.group.get(lang),
                    bg,
                );
                y += 17;
                for &(i, f) in rows {
                    let key = f.key;
                    let v = f.value(&self.options);
                    let name = f.name(lang, v);
                    let caption_owned;
                    let caption = if key == "clearCache" {
                        caption_owned = format!(
                            "{} ({:.1} MiB)",
                            f.caption.get(lang),
                            cache_bytes as f64 / (1024.0 * 1024.0)
                        );
                        caption_owned.as_str()
                    } else {
                        f.caption.get(lang)
                    };
                    let line = [x + 7, y, width - 14, row];
                    let id = Hit::Setting(i);
                    let side = if columns == 1 {
                        192
                    } else {
                        (width * 46 / 100).min(220)
                    };
                    let bx = x + width - side - 8;
                    let bw = side;
                    let box_rect = [bx, y + 1, bw, row - 3];
                    if contains(line, self.widgets.pointer) && self.popup.is_none() {
                        self.inspect = Some(i);
                    }
                    let blocked = (key == "autoUpdate" && !crate::update::supported())
                        || (key == "antiAliasingLevel"
                            && matches!(
                                self.options.get("quality", "upscaler"),
                                Some("dlss4" | "fsr3")
                            ))
                        || self.live && matches!(key, "Graphics Backend" | "GPU Adapter");
                    let color = if blocked { 0x717771 } else { INK };
                    if blocked && key == "antiAliasingLevel" && contains(line, self.widgets.pointer)
                    {
                        tip = Some("temporalAA");
                    }
                    if !matches!(f.kind, Kind::Check | Kind::Radio) {
                        if key == "code" {
                            let flag = lang
                                .code
                                .split('-')
                                .next_back()
                                .unwrap_or_default()
                                .to_ascii_uppercase();
                            ui.image(
                                &asset().join("Flags").join(format!("{flag}.png")),
                                [x + 9, y + (row - 16) / 2, 26, 16],
                            );
                        }
                        let pad = if key == "code" { 34 } else { 0 };
                        label(
                            ui,
                            [x + 8 + pad, y, bx - x - 12 - pad, row],
                            caption,
                            false,
                            color,
                        );
                    }
                    match f.kind {
                        Kind::Check => {
                            check(ui, line, caption, v.eq_ignore_ascii_case("true"), !blocked);
                            if !blocked {
                                self.widgets.hit(line, id);
                            }
                        }
                        Kind::Radio => {
                            for j in 0..2 {
                                let left = x + 8 + j * (width - 16) / 2;
                                let center = y + row / 2;
                                for (radius, c) in [
                                    (6, 0x818181),
                                    (5, WHITE),
                                    (
                                        3,
                                        if v == f.choices[j as usize] {
                                            SELECT
                                        } else {
                                            WHITE
                                        },
                                    ),
                                ] {
                                    for dy in -radius..=radius {
                                        let span = (((radius * radius - dy * dy) as f32).sqrt())
                                            .round()
                                            as i32;
                                        ui.rect([left + 7 - span, center + dy, span * 2 + 1, 1], c);
                                    }
                                }
                                label(
                                    ui,
                                    [left + 19, y, width / 2 - 22, row],
                                    term(lang, &f.choices[j as usize]),
                                    false,
                                    INK,
                                );
                                self.widgets
                                    .hit([left, y, width / 2 - 6, row], Hit::Adjust(i, j));
                            }
                        }
                        Kind::Slide => {
                            if blocked {
                                label(ui, box_rect, &name, false, EDGE);
                                y += row;
                                continue;
                            }
                            let endpoints = matches!(key, "transparencyMode" | "hudSize");
                            let mid = y + if endpoints { 7 } else { row / 2 };
                            let range = f.range;
                            let val = v.parse::<f64>().unwrap_or_default();
                            let t = ((val - range.min) / (range.max - range.min)).clamp(0., 1.);
                            let len = if endpoints { bw - 6 } else { bw - 59 };
                            ui.rect([bx, mid - 2, len, 4], 0xc9c9c9);
                            for tick in 0..=4 {
                                ui.rect([bx + tick * len / 4, mid + 4, 1, 2], 0x8d958f);
                            }
                            ui.rect(
                                [bx + (t * f64::from(len)) as i32 - 4, mid - 6, 9, 12],
                                SELECT,
                            );
                            if endpoints {
                                let labels = if key == "hudSize" {
                                    ["Small", "Normal", "Large"]
                                } else {
                                    ["Sharp", "", "Smooth"]
                                };
                                for (n, k) in labels.into_iter().enumerate() {
                                    let text = term(lang, k);
                                    let width = ui.width(text, 11, false);
                                    ui.text(
                                        bx + n as i32 * (len - width) / 2,
                                        y + row - 12,
                                        text,
                                        11,
                                        false,
                                        INK,
                                    );
                                }
                            } else {
                                label(ui, [bx + len + 8, y, 55, row], &name, false, INK);
                            }
                            self.widgets
                                .hit([bx - 4, y, len + 9, row], Hit::Slide(i, bx, len));
                        }
                        Kind::Folder => {
                            let left = x + width / 3;
                            let r = [left, y + 5, x + width - 105 - left, row - 10];
                            sunken(ui, r);
                            let entry = self
                                .folder_metrics
                                .entry(i)
                                .or_insert_with(|| (r, Vec::new(), 0));
                            entry.0 = r;
                            if let Some((active, edit)) = &mut self.folder_edit
                                && *active == i
                            {
                                edit.draw_in(ui, r, &mut entry.1, &mut entry.2);
                            } else {
                                let shown = folder_display(&self.options, key);
                                location::draw_static_line(
                                    ui,
                                    r,
                                    &shown,
                                    &mut entry.1,
                                    &mut entry.2,
                                );
                            }
                            self.widgets.hit(r, Hit::FolderText(i));
                            self.widgets.button(
                                ui,
                                [x + width - 96, y + 4, 86, row - 8],
                                id,
                                term(lang, "folder"),
                                true,
                            );
                        }
                        Kind::Action => {
                            self.widgets.button(ui, box_rect, id, term(lang, key), true)
                        }
                        Kind::Spin | Kind::Combo => {
                            let [_, top, _, height] = box_rect;
                            ui.rect(box_rect, if blocked { FACE } else { WHITE });
                            ui.border(
                                box_rect,
                                if contains(box_rect, self.widgets.pointer) {
                                    SELECT
                                } else {
                                    0xadadad
                                },
                            );
                            let current = self
                                .number
                                .as_ref()
                                .filter(|(index, _)| *index == i)
                                .map_or(name.as_str(), |(_, s)| s.as_str());
                            let current = if blocked && key == "antiAliasingLevel" {
                                term(lang, "off")
                            } else {
                                current
                            };
                            label(ui, [bx + 4, y, bw - 23, row], current, false, color);
                            if !blocked {
                                self.widgets.hit(box_rect, id);
                            }
                            if f.kind == Kind::Spin {
                                for (j, delta) in [1, -1].into_iter().enumerate() {
                                    let r = [
                                        bx + bw - 17,
                                        top + 1 + j as i32 * (height - 2) / 2,
                                        16,
                                        (height - 1) / 2,
                                    ];
                                    ui.rect(r, FACE);
                                    ui.border(r, 0xd4d4d4);
                                    arrow(ui, r, delta == 1, color);
                                    if !blocked {
                                        self.widgets.hit(r, Hit::Adjust(i, delta));
                                    }
                                }
                            } else {
                                arrow(ui, [bx + bw - 19, top, 18, height], false, color);
                                if self.popup == Some(id) {
                                    popup = Some((i, box_rect));
                                }
                            }
                        }
                    }
                    y += row;
                }
                y += 9;
            }
            end = end.max(y);
        }
        if self.options_tab == 2 {
            self.devices.draw(
                &mut self.widgets,
                lang,
                &self.options,
                ui,
                [168, end, w - 181, h - end - 10],
            );
        }
        if let Some((i, [left, top, bw, bh])) = popup {
            let f = &self.fields[i];
            let choices = f
                .choices
                .iter()
                .enumerate()
                .filter(|(_, v)| crate::hardware::visible(hw, f.key, v))
                .collect::<Vec<_>>();
            let rows = choices.len().clamp(1, 19);
            let cols = choices.len().div_ceil(rows).max(1) as i32;
            let width = bw.max(195).min((w - 16) / cols);
            let x = left.min(w - 8 - width * cols);
            let y = (top + bh).min(h - 8 - rows as i32 * 23);
            for (n, (original, value)) in choices.into_iter().enumerate() {
                let r = [
                    x + (n / rows) as i32 * width,
                    y + (n % rows) as i32 * 23,
                    width,
                    23,
                ];
                let hot = contains(r, self.widgets.pointer);
                let selected = hot || value == f.value(&self.options);
                ui.rect(r, if selected { SELECT } else { WHITE });
                let title = f.name(lang, value);
                label(
                    ui,
                    [r[0] + 6, r[1], width - 8, 23],
                    &title,
                    false,
                    if selected { WHITE } else { INK },
                );
                self.widgets.hit(r, Hit::Choice(original));
            }
            ui.border([x, y, width * cols, rows as i32 * 23], EDGE);
        }
        self.footer(ui, w, h);
        if let Some(id) = tip {
            let [x, y] = self.widgets.pointer;
            let text = term(lang, id);
            let width = ui.width(text, 12, false) + 16;
            let r = [x.min(w - width - 4), (y + 18).min(h - 29), width, 24];
            ui.rect(r, 0xfffce0);
            ui.border(r, EDGE);
            label(ui, [r[0] + 6, r[1], width - 10, 24], text, false, INK);
        }
    }
    pub(crate) fn finish_number(&mut self) {
        self.commit_folder_edit();
        self.finish_number_only();
    }
    pub(super) fn finish_number_only(&mut self) {
        if let Some((i, s)) = self.number.take()
            && let Ok(v) = s.parse::<f64>()
            && v.is_finite()
        {
            let result = self.fields[i].range.adjust(v);
            if let Err(e) = self.select_setting(i, &result) {
                self.status = e.to_string();
            }
        }
    }
    pub(super) fn folder_display_value(&self, index: usize) -> String {
        let Some(field) = self.fields.get(index) else {
            return String::new();
        };
        folder_display(&self.options, field.key)
    }
    pub(super) fn commit_folder_edit(&mut self) {
        if let Some((index, edit)) = self.folder_edit.take()
            && let Some(field) = self.fields.get(index)
        {
            let value = edit.text.trim().trim_matches('"');
            if let Err(e) = self.options.set(field.section, field.key, value) {
                self.status = e.to_string();
            }
        }
    }
    pub(super) fn click_folder_text(&mut self, index: usize, double: bool, shift: bool) {
        self.inspect = Some(index);
        let px = self.widgets.pointer[0];
        if let Some((active, edit)) = &mut self.folder_edit
            && *active == index
        {
            edit.click_existing(px, double, shift);
            return;
        }
        self.commit_folder_edit();
        let shown = self.folder_display_value(index);
        let (rect, stops, scroll) =
            self.folder_metrics
                .get(&index)
                .cloned()
                .unwrap_or(([0; 4], Vec::new(), 0));
        let mut edit = location::Address::new(shown, stops, scroll, rect);
        edit.begin_unfocused_click(px, double);
        self.folder_edit = Some((index, edit));
    }
    pub(super) fn right_click_folder_text(&mut self, index: usize) {
        self.inspect = Some(index);
        if self.folder_edit.as_ref().is_none_or(|(i, _)| *i != index) {
            self.commit_folder_edit();
            let shown = self.folder_display_value(index);
            let (rect, stops, scroll) =
                self.folder_metrics
                    .get(&index)
                    .cloned()
                    .unwrap_or(([0; 4], Vec::new(), 0));
            let edit = location::Address::new(shown, stops, scroll, rect);
            self.folder_edit = Some((index, edit));
        } else if let Some((_, edit)) = &mut self.folder_edit {
            edit.stop_drag();
        }
        let (has_sel, has_text) = self.folder_edit.as_ref().map_or((false, false), |(_, e)| {
            (!e.selection().is_empty(), !e.text.is_empty())
        });
        self.context = Some((
            ContextTarget::OptionFolder(index),
            text::ContextMenu::editable(has_sel, has_text, self.widgets.pointer),
        ));
    }
    pub(super) fn edit_folder_key(&mut self, code: KeyCode, text_in: &str, mods: i32) -> bool {
        let Some((_, edit)) = &mut self.folder_edit else {
            return false;
        };
        match code {
            KeyCode::Escape => self.folder_edit = None,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Tab => self.commit_folder_edit(),
            _ => {
                if let Err(e) = edit.edit(code, text_in, mods, &mut self.clipboard) {
                    self.status = e.to_string();
                }
            }
        }
        true
    }
    pub(super) fn edit_number(&mut self, code: KeyCode, text: &str) -> bool {
        let Some((_, s)) = &mut self.number else {
            return false;
        };
        match code {
            KeyCode::Backspace => {
                s.pop();
            }
            KeyCode::Escape => self.number = None,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Tab => self.finish_number(),
            _ => {
                if s.len() < 12 {
                    s.extend(text.chars().filter(|c| c.is_ascii_digit() || *c == '.'));
                }
            }
        }
        true
    }
    pub(super) fn option_hit(&mut self, index: usize) -> Result<()> {
        if self.fields[index].kind == Kind::Spin {
            self.inspect = Some(index);
            self.number = Some((index, String::new()));
            return Ok(());
        }
        self.setting_input(index, 0)
    }
    pub(super) fn option_wheel(&mut self, delta: i32) -> Result<()> {
        match self.widgets.hovered() {
            Some(Hit::Adjust(i, _) | Hit::Slide(i, _, _) | Hit::Setting(i))
                if matches!(self.fields[i].kind, Kind::Spin | Kind::Slide) =>
            {
                self.setting_input(i, delta)
            }
            _ => Ok(()),
        }
    }
    pub(super) fn choose(&mut self, n: usize) -> Result<()> {
        match self.popup.take() {
            Some(Hit::Signals) => {
                if let Some(path) = self.panes[0].selected.as_deref() {
                    let pack = std::iter::once("")
                        .chain(crate::ui::signal_sets().iter().map(|v| v.0.as_str()))
                        .nth(n)
                        .context("unknown signal set")?;
                    self.options.set_signals(path, pack)?;
                }
            }
            Some(Hit::RouteHeading) => {
                if let Some(path) = self.panes[0].selected.as_deref() {
                    let mut entry = self.route_env.get_or_default(path);
                    if n == 0 {
                        entry.use_route_light = true;
                    } else if let Some(&deg) =
                        [0.0, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0].get(n - 1)
                    {
                        entry.use_route_light = false;
                        entry.heading_deg = deg;
                    }
                    self.route_env.set(path, entry);
                    let _ = self.route_env.save_default();
                }
            }
            Some(Hit::RouteRegion) => {
                if let Some(path) = self.panes[0].selected.as_deref() {
                    let presets = [
                        openbve_math::RegionPreset::HongKong,
                        openbve_math::RegionPreset::Tokyo,
                        openbve_math::RegionPreset::Taipei,
                        openbve_math::RegionPreset::London,
                    ];
                    if let Some(&preset) = presets.get(n) {
                        let (lat, lon, _) = preset.coords();
                        let mut entry = self.route_env.get_or_default(path);
                        entry.latitude = lat;
                        entry.longitude = lon;
                        self.route_env.set(path, entry);
                        let _ = self.route_env.save_default();
                    }
                }
            }
            Some(Hit::History(i)) => {
                if let Some(path) = self.panes[i].folders().get(n) {
                    self.navigate(i, path.clone(), true);
                }
            }
            Some(Hit::Mode) => self.options.set("simulation", "mode", MODES[n])?,
            Some(Hit::Browser(i, 2)) => {
                self.options.set(
                    "encoding",
                    if i == 0 { "route" } else { "train" },
                    ENCODINGS[n].0,
                )?;
                let p = &mut self.panes[i];
                p.encoding = n;
                if let Some(path) = p.selected.clone() {
                    p.select(path);
                }
            }
            Some(Hit::Setting(index)) => {
                let val = self.fields[index]
                    .choices
                    .get(n)
                    .cloned()
                    .context("choice")?;
                self.select_setting(index, &val)?;
            }
            Some(Hit::Package(action)) => self.choose_package_type(action, n),
            _ => {}
        }
        Ok(())
    }
    pub(super) fn review_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let lang = &self.lang;
        let block = |ui: &mut Ui, y, key, title| {
            bar(
                ui,
                [168, y, w - 176, 24],
                tr(lang, &format!("review.{key}"), title),
            )
        };
        block(ui, 40, "conditions", "Conditions");
        let Some(row) = self.review.first().filter(|r| r.len() >= 5) else {
            label(ui, [180, 74, w - 196, 26], "No recorded game.", false, INK);
            return;
        };
        for (i, (key, title)) in [
            ("conditions_route", "Route"),
            ("conditions_train", "Train"),
            ("score_rating_achieved", "Score"),
            ("score_rating_maximum", "Maximum"),
            ("score_rating_ratio", "Rating"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 71 + i as i32 * 26 + if i >= 2 { 33 } else { 0 };
            label(
                ui,
                [180, y, 152, 24],
                tr(lang, &format!("review.{key}"), title),
                true,
                INK,
            );
            label(ui, [338, y, w - 360, 24], &row[i], false, INK);
        }
        block(ui, 126, "score", "Score");
        block(ui, 242, "score_log", "Score log");
        column_headers(ui, [168, 273, w - 176, h - 281]);
        let columns = [
            (176, 120, "time", "Time"),
            (296, 120, "position", "Position"),
            (416, 96, "value", "Points"),
            (512, w - 528, "reason", "Reason"),
        ];
        for (x, width, key, title) in columns {
            column_end(ui, x + width - 4, 273);
            label(
                ui,
                [x, 273, width, 24],
                tr(lang, &format!("review.score_log_list_{key}"), title),
                true,
                INK,
            );
        }
        for (n, row) in self
            .review
            .iter()
            .skip(1 + self.review_scroll)
            .take(((h - 308) / ROW) as usize)
            .enumerate()
        {
            for ((x, width, _, _), value) in columns.iter().zip(row) {
                label(
                    ui,
                    [*x, 298 + n as i32 * ROW, *width, ROW],
                    value,
                    false,
                    INK,
                );
            }
        }
    }
}

fn folder_display(options: &Options, key: &str) -> String {
    let v = options.get("packages", key).unwrap_or_default();
    let path = if v.is_empty() {
        match key {
            "routeDirectory" => legacy().join("Railway"),
            "trainDirectory" => legacy().join("Train"),
            "otherDirectory" => legacy().join("Other"),
            _ => PathBuf::new(),
        }
    } else {
        PathBuf::from(v)
    };
    location::display(&path)
}

fn clear_rr(o: &mut Options) -> Result<()> {
    o.set("quality", "rayReconstruction", "false")?;
    if o.get("quality", "denoiser") == Some("rr") {
        o.set("quality", "denoiser", "auto")?;
    }
    Ok(())
}

fn arrow(ui: &mut Ui, [x, y, w, h]: Rect, up: bool, c: u32) {
    for i in 0..3 {
        ui.rect(
            [
                x + w / 2 - i,
                y + h / 2 + if up { i - 1 } else { 1 - i },
                1 + 2 * i,
                1,
            ],
            c,
        );
    }
}
pub(super) fn check(ui: &mut Ui, [x, y, w, h]: Rect, title: &str, on: bool, enabled: bool) {
    let r = [x, y + (h - 13) / 2, 13, 13];
    ui.rect(
        r,
        if !enabled {
            FACE
        } else if on {
            SELECT
        } else {
            WHITE
        },
    );
    ui.border(r, if on && enabled { SELECT } else { EDGE });
    if on {
        for d in 0..2 {
            ui.line([x + 2, r[1] + 6 + d], [x + 5, r[1] + 9 + d], WHITE);
            ui.line([x + 5, r[1] + 9 + d], [x + 10, r[1] + 3 + d], WHITE);
        }
    }
    label(
        ui,
        [x + 19, y, w - 20, h],
        title,
        false,
        if enabled { INK } else { EDGE },
    );
}
