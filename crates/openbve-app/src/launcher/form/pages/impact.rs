//! The same policy and inspector drive the launcher and paused driving overlay.
use super::*;
use crate::hardware;
use openbve_rhi::HardwareCapabilities;

pub(crate) fn apply_mode(key: &str) -> &'static str {
    match key {
        "autoUpdate" | "GPU Adapter" | "Graphics Backend" | "console" | "mcpBridge"
        | "debugLog" => "restart",
        "joystickAxisthreshold"
        | "useJoysticks"
        | "joystickAxisEB"
        | "derailments"
        | "acceleratedtimefactor"
        | "volume"
        | "number"
        | "folder"
        | "hudSize"
        | "cabSway"
        | "toppling"
        | "loadingsway"
        | "terminal"
        | "VRAM Budget"
        | "Graphics Mode"
        | "upscaler"
        | "profile"
        | "sharpness"
        | "dlssPreset"
        | "rayReconstruction"
        | "rrPreset"
        | "frameGeneration"
        | "multiplier"
        | "reflex"
        | "rtSun"
        | "rtao"
        | "rtgi"
        | "cutoutLayers"
        | "spp"
        | "giBounces"
        | "giDistance"
        | "reflections"
        | "roughness"
        | "denoiser"
        | "capsuleFit"
        | "legacyGlow"
        | "anisotropicFilteringLevel"
        | "antiAliasingLevel"
        | "transparencyMode"
        | "viewingDistance"
        | "interpolation"
        | "nearclipscenery"
        | "nearclipcab"
        | "enabled"
        | "maxMib"
        | "clearCache"
        | "look"
        | "sky"
        | "sunDate"
        | "tunnelSkyCut"
        | "autoExposure"
        | "farFade"
        | "weather"
        | "headlight" => "live",
        _ if key.starts_with("shadow") => "live",
        _ => "routeReload",
    }
}
impl Form {
    pub(in super::super) fn capabilities(&self) -> HardwareCapabilities {
        let mut h = hardware::selected(&self.options, self.hw);
        if self.options.get("quality", "frameGeneration") == Some("fsr3") {
            h.mfg = false;
        }
        h
    }
    pub(in super::super) fn preset(&mut self, i: usize) -> Result<()> {
        let h = self.capabilities();
        hardware::preset(&mut self.options, h, i)
    }
    pub(super) fn bar(&mut self, ui: &mut Ui, w: i32) {
        let lang = &self.lang;
        let h = self.capabilities();
        let active = self.options.get("quality", "preset").unwrap_or("Custom");
        let choices = hardware::PRESETS
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 4 || hardware::overdrive(h));
        let width = (w - 168 - 150) / if hardware::overdrive(h) { 6 } else { 5 };
        for (pos, (i, name)) in choices.enumerate() {
            let rect = [166 + pos as i32 * width, 36, width - 3, 24];
            self.widgets.button(
                ui,
                rect,
                Hit::Preset(i),
                term(lang, &format!("preset{i}")),
                true,
            );
            if active == *name {
                ui.rect([rect[0] + 3, 58, rect[2] - 6, 3], 0x387c31);
            }
        }
        self.widgets.button(
            ui,
            [w - 151, 36, 144, 24],
            Hit::AutoDetect,
            term(lang, "detect"),
            true,
        );
    }
    pub(super) fn footer(&self, ui: &mut Ui, w: i32, y: i32) {
        let lang = &self.lang;
        let Some(field) = self
            .inspect
            .and_then(|i| self.fields.get(i))
            .filter(|f| f.tab == self.options_tab)
            .or_else(|| {
                self.fields.iter().find(|f| {
                    f.tab == self.options_tab && (self.options_tab != 3 || f.key == "Graphics Mode")
                })
            })
        else {
            return;
        };
        let k = field.key;
        let (mut cost, desc) = field.impact;
        if k == "Graphics Mode" {
            cost = match field.value(&self.options) {
                "Classic" => [1, 1, 1],
                "Enhanced" => [2, 2, 2],
                "Path Traced" => [4, 2, 3],
                _ if self.capabilities().hardware_rt => [3, 2, 3],
                _ => [2, 2, 2],
            };
        }
        ui.rect([164, y, w - 169, 57], 0xe8f1fa);
        ui.rect([164, y, 4, 57], 0x497297);
        let title = format!("{}  ·  {}", field.caption.get(lang), desc.get(lang));
        label(ui, [175, y + 2, w - 185, 23], &title, false, INK);
        let warn = u64::from(self.options.graphics().vram_mib) << 20 > self.hw.texture_budget();
        let mut x = 175;
        for (n, id) in ["gpuImpact", "cpuImpact", "memImpact"]
            .into_iter()
            .enumerate()
        {
            let severity = if n == 2 && warn { 4 } else { cost[n] };
            let level = if n == 2 && warn {
                "overBudget".into()
            } else {
                format!("impact{severity}")
            };
            let title = format!("{}  {}", term(lang, id), term(lang, &level));
            let width = ui.width(&title, 12, false) + 16;
            ui.rect(
                [x, y + 28, width, 22],
                [0xd4dfe7, 0xccead4, 0xffedb9, 0xffd2ad, 0xffbeba][severity],
            );
            label(ui, [x + 7, y + 28, width - 8, 22], &title, false, INK);
            x += width + 7;
        }
        label(
            ui,
            [x + 5, y + 28, w - x - 18, 22],
            term(lang, apply_mode(k)),
            true,
            0x234b71,
        );
    }
}

pub(super) fn description(key: &str) -> Option<([usize; 3], Text)> {
    include_str!("../impact.txt").lines().find_map(|line| {
        let mut fields = line.split(';');
        let cost = fields.next()?.as_bytes();
        if !fields.next()?.split('|').any(|k| k == key) {
            return None;
        }
        let &[gpu, cpu, memory] = cost else {
            return None;
        };
        if !(b'0'..=b'4').contains(&gpu) || ![cpu, memory].iter().all(|v| (b'0'..=b'3').contains(v))
        {
            return None;
        }
        Some((
            [gpu, cpu, memory].map(|n| usize::from(n - b'0')),
            Text([fields.next()?, fields.next()?, fields.next()?]),
        ))
    })
}
