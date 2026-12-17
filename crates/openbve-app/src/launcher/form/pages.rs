//! formMain.cs options and review. Store native Options.cs keys rather than UI captions.
use super::*;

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

pub(super) struct Setting {
    tab: usize,
    section: &'static str,
    pub(super) key: &'static str,
    translation: &'static str,
    caption: &'static str,
    choices: Vec<String>,
}
fn hud_folders() -> Vec<String> {
    let mut skins = fs::read_dir(asset().join("In-game"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| p.join("interface.cfg").is_file())
        .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
        .collect::<Vec<_>>();
    skins.sort_by_key(|s| (!s.eq_ignore_ascii_case("Default"), s.to_ascii_lowercase()));
    skins
}
pub(super) fn fields() -> Vec<Setting> {
    let mut languages = fs::read_dir(asset().join("Languages"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlf")))
        .filter_map(|p| p.file_stem()?.to_str().map(str::to_owned))
        .collect::<Vec<_>>();
    languages.sort_by_key(|s| (s != "en-US", s.to_owned()));
    let mut fields = vec![
        Setting {
            tab: 0,
            section: "language",
            key: "code",
            translation: "language",
            caption: "Language",
            choices: languages,
        },
        Setting {
            tab: 0,
            section: "interface",
            key: "folder",
            translation: "misc_interface",
            caption: "HUD",
            choices: hud_folders(),
        },
    ];
    for (section, key, translation, caption, choices) in [
        (
            "interface",
            "accessibility",
            "misc_accessibility",
            "Accessibility",
            "false|true",
        ),
        (
            "display",
            "mode",
            "display_mode",
            "Mode",
            "window|fullscreen",
        ),
        (
            "display",
            "vsync",
            "display_vsync",
            "Vertical sync",
            "true|false",
        ),
        (
            "display",
            "windowWidth",
            "display_window_width",
            "Window width",
            "960|800|1024|1280|1366|1600|1920|2560|3840",
        ),
        (
            "display",
            "windowHeight",
            "display_window_height",
            "Window height",
            "600|720|768|900|1080|1440|2160",
        ),
        (
            "display",
            "Graphics Backend",
            "",
            "Graphics Backend",
            if cfg!(windows) {
                "Vulkan 1.3|DirectX 12|DirectX 11|Auto"
            } else {
                "Vulkan 1.3"
            },
        ),
        (
            "display",
            "GPU Adapter",
            "",
            "GPU Adapter",
            "Auto|0|1|2|3|4|5|6|7",
        ),
        (
            "quality",
            "Graphics Mode",
            "",
            "Graphics mode",
            "Auto|Classic|Enhanced|Ray Traced",
        ),
        (
            "quality",
            "Ray Tracing",
            "",
            "Ray Tracing",
            "Auto|On|Off|Path",
        ),
        (
            "quality",
            "VRAM Budget",
            "",
            "VRAM Budget (MiB)",
            "0|512|1024|2048|3072|4096|6144|8192|12288|16384|24576|32768",
        ),
        (
            "quality",
            "viewingDistance",
            "quality_distance_viewingdistance",
            "Viewing distance (m)",
            "600|200|400|800|1000|1200|1600|2000|3200",
        ),
        (
            "quality",
            "anisotropicFilteringLevel",
            "quality_interpolation_anisotropic_level",
            "Anisotropic filtering",
            "0|16|8|4|2|1",
        ),
        (
            "quality",
            "antiAliasingLevel",
            "quality_interpolation_antialiasing_level",
            "Anti-aliasing",
            "0|2|4|8",
        ),
        (
            "objectOptimization",
            "basicThreshold",
            "",
            "Basic threshold",
            "10000|0|250|500|1000|2000|4000",
        ),
        (
            "objectOptimization",
            "vertexCulling",
            "",
            "Vertex culling",
            "false|true",
        ),
        (
            "simulation",
            "toppling",
            "misc_simulation_toppling",
            "Toppling",
            "true|false",
        ),
        (
            "simulation",
            "collisions",
            "misc_simulation_collisions",
            "Collisions",
            "true|false",
        ),
        (
            "simulation",
            "derailments",
            "misc_simulation_derailments",
            "Derailments",
            "true|false",
        ),
        (
            "simulation",
            "loadingsway",
            "misc_simulation_loadingsway",
            "Loading sway",
            "false|true",
        ),
        (
            "simulation",
            "blackbox",
            "misc_simulation_blackbox",
            "Black box",
            "false|true",
        ),
        (
            "sound",
            "range",
            "misc_sound_range",
            "Range",
            "Low|Medium|High",
        ),
        (
            "sound",
            "number",
            "misc_sound_number",
            "Number of sounds",
            "16|32|64|128|256",
        ),
        (
            "verbosity",
            "showWarningMessages",
            "misc_verbosity_warning",
            "Show warnings",
            "true|false",
        ),
        (
            "verbosity",
            "showErrorMessages",
            "misc_verbosity_error",
            "Show errors",
            "true|false",
        ),
    ] {
        fields.push(Setting {
            tab: 0,
            section,
            key,
            translation,
            caption,
            choices: choices.split('|').map(str::to_owned).collect(),
        });
    }
    // Options.cs SaveOptions and OpenBveApi/System/BaseOptions.cs. Keep
    // compatibility settings even where a native backend ignores a GL option.
    for (tab, section, key, caption, choices) in [
        (
            1,
            "interface",
            "timetablemode",
            "Timetable",
            "Default|AutoGenerated|PreferCustom|None",
        ),
        (1, "interface", "kioskMode", "Kiosk mode", "false|true"),
        (
            1,
            "interface",
            "kioskModeTimer",
            "Kiosk timeout (s)",
            "300|30|60|120|600|900",
        ),
        (
            1,
            "interface",
            "accessibilitytempostopcue",
            "Tempo stop cue",
            "false|true",
        ),
        (
            1,
            "interface",
            "font",
            "Font",
            "Segoe UI|Arial|Microsoft JhengHei|Meiryo",
        ),
        (
            1,
            "interface",
            "dailybuildupdates",
            "Daily builds",
            "false|true",
        ),
        (
            1,
            "display",
            "preferNativeBackend",
            "Prefer native backend",
            "false|true",
        ),
        (
            1,
            "display",
            "fullscreenWidth",
            "Fullscreen width",
            "0|1024|1280|1366|1600|1920|2560|3840",
        ),
        (
            1,
            "display",
            "fullscreenHeight",
            "Fullscreen height",
            "0|768|720|900|1080|1440|2160",
        ),
        (1, "display", "fullscreenBits", "Color depth", "32|24|16"),
        (
            1,
            "display",
            "mainmenuWidth",
            "Menu width",
            "0|960|1024|1280|1600|1920",
        ),
        (
            1,
            "display",
            "mainmenuHeight",
            "Menu height",
            "0|720|768|900|1080",
        ),
        (
            1,
            "display",
            "loadInAdvance",
            "Load in advance",
            "false|true",
        ),
        (
            1,
            "display",
            "unloadtextures",
            "Unload textures",
            "false|true",
        ),
        (
            1,
            "display",
            "forwardsCompatibleContext",
            "Forward compatible GL",
            "false|true",
        ),
        (
            1,
            "display",
            "uiscalefactor",
            "UI scale",
            "auto|75|90|100|110|125|150|175|200|225|250|300",
        ),
        (
            1,
            "display",
            "cameraInteriorTransition",
            "Interior transition",
            "true|false",
        ),
        (
            1,
            "display",
            "cameraExteriorTransition",
            "Exterior transition",
            "true|false",
        ),
        (
            1,
            "display",
            "cameraTransitionSpeed",
            "Transition speed",
            "0.4|0.1|0.2|0.8|1",
        ),
        (
            1,
            "controls",
            "useJoysticks",
            "Enable joysticks",
            "true|false",
        ),
        (
            1,
            "controls",
            "joystickAxisEB",
            "Axis emergency brake",
            "true|false",
        ),
        (
            1,
            "controls",
            "joystickAxisthreshold",
            "Axis threshold",
            "0|0.05|0.1|0.15|0.2|0.25|0.5",
        ),
        (
            1,
            "controls",
            "keyRepeatDelay",
            "Repeat delay (ms)",
            "500|100|250|750|1000",
        ),
        (
            1,
            "controls",
            "keyRepeatInterval",
            "Repeat interval (ms)",
            "100|25|50|150|200",
        ),
        (
            1,
            "controls",
            "raildrivermph",
            "RailDriver mph",
            "true|false",
        ),
        (
            2,
            "quality",
            "interpolation",
            "Interpolation",
            "BilinearMipmapped|NearestNeighbor|Bilinear|NearestNeighborMipmapped|TrilinearMipmapped|AnisotropicFiltering",
        ),
        (
            2,
            "quality",
            "anisotropicFilteringMaximum",
            "Anisotropy limit",
            "0|2|4|8|16",
        ),
        (2, "quality", "transparencyMode", "Transparency", "1|0|2"),
        (
            2,
            "quality",
            "oldtransparencymode",
            "Legacy transparency",
            "true|false",
        ),
        (2, "quality", "instancedalpha", "Instanced alpha", "1|0|2"),
        (
            2,
            "quality",
            "nearclipscenery",
            "Scenery near clip",
            "0.5|0.1|0.2|1",
        ),
        (
            2,
            "quality",
            "nearclipcab",
            "Cab near clip",
            "0.025|0.01|0.05|0.1",
        ),
        (
            2,
            "quality",
            "nearclipbase",
            "Base near clip",
            "0.2|0.1|0.5",
        ),
        (
            2,
            "quality",
            "quadLeafSize",
            "Quadtree leaf size",
            "60|20|40|80|100",
        ),
        (
            2,
            "quality",
            "motionBlur",
            "Motion blur",
            "None|Low|Medium|High",
        ),
        (
            2,
            "quality",
            "fpslimit",
            "Frame limit",
            "0|30|60|90|120|144|165|240",
        ),
        (
            2,
            "quality",
            "shadowresolution",
            "Resolution",
            "Off|Low|Medium|High|Ultra",
        ),
        (
            2,
            "quality",
            "shadowdrawdistance",
            "Draw distance",
            "Medium|Near|Far|VeryFar|ViewingDistance",
        ),
        (2, "quality", "shadowcascades", "Cascades", "3|1|2|4"),
        (
            2,
            "quality",
            "shadowstrength",
            "Strength",
            "0.7|0.25|0.5|0.8|1",
        ),
        (2, "quality", "shadowbias", "Bias", "0.0001|0|0.0005|0.001"),
        (
            2,
            "quality",
            "shadownormalbias",
            "Normal bias",
            "0.8|0|0.3|0.5|1",
        ),
        (
            2,
            "quality",
            "shadowfiltercascades",
            "Filter cascades",
            "true|false",
        ),
        (2, "quality", "shadowsmooth", "Smooth shadows", "false|true"),
        (
            2,
            "quality",
            "shadowautocascaderesolution",
            "Auto resolution",
            "true|false",
        ),
        (
            2,
            "quality",
            "shadowfilterradius",
            "Filter radius",
            "1.5|1|2|2.5",
        ),
        (
            3,
            "simulation",
            "mode",
            "Driving mode",
            "Normal|Arcade|Expert|Developer",
        ),
        (
            3,
            "simulation",
            "acceleratedtimefactor",
            "Time acceleration",
            "5|2|3|4|10",
        ),
        (
            3,
            "simulation",
            "enablebvetshacks",
            "BVE compatibility",
            "true|false",
        ),
        (
            3,
            "simulation",
            "enablebve5scriptedtrain",
            "BVE5 scripted trains",
            "true|false",
        ),
        (3, "verbosity", "debugLog", "Debug logging", "false|true"),
        (3, "packages", "compression", "Compression", "Zip|TarGZ|BZ2"),
        (3, "Parsers", "xObject", "X parser", "1|0|2|3"),
        (3, "Parsers", "objObject", "OBJ parser", "0|1|2"),
        (3, "Parsers", "gdiplus", "GDI+ decoding", "false|true"),
        (3, "Touch", "cursor", "Cursor", "nk.png"),
        (3, "Touch", "panel2extended", "Extended panel", "false|true"),
        (
            3,
            "Touch",
            "panel2extendedminsize",
            "Minimum size",
            "128|64|256|512",
        ),
    ] {
        fields.push(Setting {
            tab,
            section,
            key,
            translation: "",
            caption,
            choices: choices.split('|').map(str::to_owned).collect(),
        });
    }
    if cfg!(windows)
        && (cfg!(test)
            || std::env::current_exe().is_ok_and(|exe| {
                exe.with_file_name("temporal")
                    .join("ModernBVETemporal.dll")
                    .is_file()
            }))
    {
        for (key, caption, choices) in [
            (
                "upscaler",
                "DX12 reconstruction",
                "native|dlss4|dlaa|fsr3|fsr3-native|dlss-rr|dlaa-rr",
            ),
            ("frameGeneration", "DX12 frame generation", "off|dlss|fsr3"),
        ] {
            fields.push(Setting {
                tab: 2,
                section: "quality",
                key,
                translation: "",
                caption,
                choices: choices.split('|').map(str::to_owned).collect(),
            });
        }
    }
    fields
}

impl Form {
    pub(super) fn choose(&mut self, n: usize) -> Result<()> {
        match self.popup.take() {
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
                let field = &self.fields[index];
                if let Some(val) = field.choices.get(n) {
                    if field.section == "language" {
                        self.lang = language(val)?;
                    }
                    if field.key == "uiscalefactor" {
                        // C# BaseOptions expects an integer. Keep the precise Rust value separately.
                        let legacy = (val.parse::<u16>().unwrap_or(100) + 50) / 100;
                        self.options.set("display", "uiScalePercent", val)?;
                        self.options
                            .set("display", "uiscalefactor", &legacy.to_string())?;
                    } else {
                        self.options.set(field.section, field.key, val)?;
                        if field.key == "Graphics Mode" {
                            let rt = match val.as_str() {
                                "Classic" | "Enhanced" => "Off",
                                "Ray Traced" => "On",
                                _ => "Auto",
                            };
                            self.options.set("quality", "Ray Tracing", rt)?;
                        } else if field.key == "Ray Tracing" {
                            let mode = match val.as_str() {
                                "On" | "Path" => "Ray Traced",
                                "Off" => "Enhanced",
                                _ => "Auto",
                            };
                            self.options.set("quality", "Graphics Mode", mode)?;
                        }
                        match field.key {
                            "Ray Tracing" | "Graphics Mode"
                                if matches!(val.as_str(), "Off" | "Enhanced" | "Classic") =>
                            {
                                match self.options.get("quality", "upscaler") {
                                    Some("dlss-rr") => {
                                        self.options.set("quality", "upscaler", "dlss4")?
                                    }
                                    Some("dlaa-rr") => {
                                        self.options.set("quality", "upscaler", "dlaa")?
                                    }
                                    _ => {}
                                }
                            }
                            "Ray Tracing" | "Graphics Mode"
                                if matches!(val.as_str(), "On" | "Path" | "Ray Traced")
                                    && self.options.get("display", "Graphics Backend")
                                        == Some("DirectX 11") =>
                            {
                                self.options
                                    .set("display", "Graphics Backend", "DirectX 12")?;
                            }
                            "Graphics Backend" if val != "DirectX 12" => {
                                if val == "DirectX 11"
                                    && matches!(
                                        self.options.get("quality", "Ray Tracing"),
                                        Some("On" | "Path")
                                    )
                                {
                                    self.options.set("quality", "Ray Tracing", "Auto")?;
                                    self.options.set("quality", "Graphics Mode", "Auto")?;
                                }
                                self.options.set("quality", "upscaler", "native")?;
                                self.options.set("quality", "frameGeneration", "off")?;
                            }
                            "upscaler" | "frameGeneration"
                                if !matches!(val.as_str(), "native" | "off") =>
                            {
                                self.options
                                    .set("display", "Graphics Backend", "DirectX 12")?;
                                if val.ends_with("-rr")
                                    && self.options.get("quality", "Ray Tracing") == Some("Off")
                                {
                                    self.options.set("quality", "Ray Tracing", "On")?;
                                    self.options.set("quality", "Graphics Mode", "Ray Traced")?;
                                }
                                let up =
                                    self.options.get("quality", "upscaler").unwrap_or("native");
                                let fg = self
                                    .options
                                    .get("quality", "frameGeneration")
                                    .unwrap_or("off");
                                if openbve_rhi::TemporalOptions::parse(up, fg).is_err() {
                                    if field.key == "upscaler" {
                                        self.options.set("quality", "frameGeneration", "off")?;
                                    } else {
                                        self.options.set("quality", "upscaler", "native")?;
                                    }
                                }
                            }
                            _ => {}
                        }
                        // A level picked directly on General must also select
                        // its corresponding interpolation mode on Quality.
                        if field.key == "anisotropicFilteringLevel" {
                            let mode = if matches!(val.as_str(), "0" | "1") {
                                "TrilinearMipmapped"
                            } else {
                                "AnisotropicFiltering"
                            };
                            self.options.set("quality", "interpolation", mode)?;
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn options_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let width = (w - 184) / 2;
        let mut rect = None;
        self.widgets.tabs(
            ui,
            [162, 38, w - 164, h - 82],
            &[
                "General",
                "Display and controls",
                "Quality and shadows",
                "Advanced",
            ],
            self.options_tab,
            Hit::OptionsTab,
        );
        let mut y = [66; 2];
        for (col, section, key, title) in [
            (0, "language", "language", "Language"),
            (0, "display", "display", "Display"),
            (0, "quality", "quality", "Quality"),
            (1, "interface", "misc_interface", "Interface"),
            (
                1,
                "objectOptimization",
                "objectOptimization",
                "Object optimization",
            ),
            (1, "simulation", "misc_simulation", "Simulation"),
            (1, "sound", "misc_sound", "Sound"),
            (1, "verbosity", "misc_verbosity", "Verbosity"),
            (1, "controls", "controls", "Controls"),
            (1, "shadows", "shadows", "Shadows"),
            (0, "packages", "packages", "Packages"),
            (0, "Parsers", "parsers", "Parsers"),
            (0, "Touch", "touch", "Touch"),
        ] {
            let belongs = |f: &Setting| {
                f.tab == self.options_tab
                    && (if f.key.starts_with("shadow") {
                        "shadows"
                    } else {
                        f.section
                    }) == section
            };
            if !self.fields.iter().any(belongs) {
                continue;
            }
            let x = 168 + col as i32 * (width + 8);
            let top = &mut y[col];
            bar(
                ui,
                [x, *top, width, 24],
                tr(&self.lang, &format!("options.{key}"), title),
            );
            *top += 29;
            for (index, f) in self.fields.iter().enumerate().filter(|(_, f)| belongs(f)) {
                let caption = tr(&self.lang, &format!("options.{}", f.translation), f.caption);
                let value = self
                    .options
                    .get(f.section, f.key)
                    .or((cfg!(windows) && f.key == "Graphics Backend").then_some("Auto"))
                    .or_else(|| f.choices.first().map(String::as_str))
                    .unwrap_or_default();
                let scale;
                let value = if f.key == "uiscalefactor" {
                    scale = crate::ui::ScaleChoice::read(&self.options).label();
                    &scale
                } else if matches!(
                    f.key,
                    "VRAM Budget" | "fullscreenWidth" | "fullscreenHeight"
                ) && value == "0"
                {
                    "Auto"
                } else if section == "language" {
                    &self.lang.name
                } else {
                    value
                };
                label(ui, [x + 5, *top, width - 152, 24], caption, false, INK);
                let box_rect = [x + width - 144, *top, 140, 24];
                self.widgets.button(
                    ui,
                    box_rect,
                    Hit::Setting(index),
                    &format!("{value}   ▾"),
                    true,
                );
                if self.popup == Some(Hit::Setting(index)) {
                    rect = Some(box_rect);
                }
                *top += 29;
            }
            *top += 7;
        }
        if let (Some(Hit::Setting(index)), Some([left, top, width, _])) = (self.popup, rect) {
            let choices = &self.fields[index].choices;
            let rows = choices.len().clamp(1, 15);
            let total = choices.len().div_ceil(rows) as i32 * width;
            let start = left.min(w - 8 - total);
            let y = (top + 24).min(h - 8 - rows as i32 * 24);
            for (n, value) in choices.iter().enumerate() {
                let x = start + (n / rows) as i32 * width;
                let scale;
                let val = if self.fields[index].key == "uiscalefactor" {
                    scale = value
                        .parse::<u16>()
                        .map_or(
                            crate::ui::ScaleChoice::Windows,
                            crate::ui::ScaleChoice::Percent,
                        )
                        .label();
                    &scale
                } else if matches!(
                    self.fields[index].key,
                    "VRAM Budget" | "fullscreenWidth" | "fullscreenHeight"
                ) && value == "0"
                {
                    "Auto"
                } else {
                    value
                };
                self.widgets.button(
                    ui,
                    [x, y + (n % rows) as i32 * 24, width, 24],
                    Hit::Choice(n),
                    val,
                    true,
                );
            }
        }
    }
    pub(super) fn packages_page(&mut self, ui: &mut Ui, w: i32, _h: i32) {
        ui.image(&menu("package"), [185, 53, 48, 48]);
        label(
            ui,
            [246, 53, w - 260, 48],
            "Content folders (read-only)",
            true,
            INK,
        );
        for (n, (folder, title)) in [
            ("Railway/Route", "Routes"),
            ("Train", "Trains"),
            ("Railway/Object", "Objects"),
            ("Railway/Sound", "Sounds"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 115 + n as i32 * 90;
            bar(ui, [168, y, w - 176, 24], title);
            ui.image(&menu("icon_folder"), [180, y + 39, 16, 16]);
            label(
                ui,
                [204, y + 33, w - 222, 28],
                &legacy().join(folder).to_string_lossy(),
                false,
                INK,
            );
        }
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
