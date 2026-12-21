//! formMain.Designer.cs panelInfo and standalone native formAbout.cs window.
use super::*;

const VERSION: &str = "v1.14.1.4rs-b4 HF1 64-bit";
pub(crate) const ABOUT_DEFAULT: [u32; 2] = [520, 420];
pub(crate) const ABOUT_MINIMUM: [u32; 2] = [440, 340];

const LICENSE_MODERNBVE: &str = include_str!("../../../../../LICENSE");
const LICENSE_OPENBVE_BSD: &str = include_str!("../../../../../LICENSE-OpenBVE-BSD");
const LICENSE_STUDIO_MIT: &str = include_str!("../../../../../LICENSE-Studio-MIT");
const LICENSE_FIDELITY_MIT: &str = include_str!("../../../../../LICENSE-Fidelity-MIT");

fn license_document() -> String {
    let rule = "-".repeat(72);
    format!(
        "ModernBVE:\n{LICENSE_MODERNBVE}\n{rule}\n\
OpenBVE (BSD-2-Clause):\n{LICENSE_OPENBVE_BSD}\n{rule}\n\
openBVE 3D Route & Asset Studio (MIT):\n{LICENSE_STUDIO_MIT}\n{rule}\n\
FidelityFX / Temporal Notice (MIT):\n{LICENSE_FIDELITY_MIT}\n{rule}\n\
Key Open-Source Rust & Runtime Dependencies:\n\
- ab_glyph (Apache-2.0)\n\
- anyhow / thiserror (MIT OR Apache-2.0)\n\
- arboard (MIT OR Apache-2.0)\n\
- ash (MIT OR Apache-2.0)\n\
- encoding_rs (Apache-2.0 OR MIT)\n\
- glam (MIT OR Apache-2.0)\n\
- gpu-allocator (MIT OR Apache-2.0)\n\
- image (MIT OR Apache-2.0)\n\
- naga (MIT OR Apache-2.0)\n\
- rodio / symphonia (MIT OR Apache-2.0 / MPL-2.0)\n\
- windows-rs (MIT OR Apache-2.0)\n\
- winit (Apache-2.0)\n"
    )
}

fn about_description(lang: &Language, graphics: &str) -> String {
    let profile = if cfg!(debug_assertions) {
        "Debug"
    } else {
        "Release"
    };
    let build = format!(
        "{} {} · {profile} · 64-bit",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let body = if matches!(lang.code.as_str(), "zh-HK" | "zh-TW") {
        "ModernBVE 是一款免費開源的多平台列車模擬器，支援 2D 及 3D 駕駛室與沿途場景。\n\
以原版 OpenBVE v1.14.1.4 原始碼作為開發參考。\n\
版權所有 © 2026 ModernBVE 貢獻者，感謝 OpenBVE 及 Studio 貢獻者。"
    } else if lang.code.eq_ignore_ascii_case("ja-JP") {
        "ModernBVE は 2D・3D 運転台とシーナリーに対応した無料のオープンソース列車シミュレーターです。\n\
OpenBVE v1.14.1.4 のソースコードを参考に開発されています。\n\
© 2026 ModernBVE 貢献者。OpenBVE・Studio 貢献者の皆様に感謝します。"
    } else {
        "ModernBVE is a free and open-source multi-platform train simulator, featuring support for 2D and 3D cabs and scenery.\n\
Built using OpenBVE v1.14.1.4 as reference.\n\
© 2026 ModernBVE contributors. With thanks to OpenBVE and Studio contributors."
    };
    if graphics.is_empty() {
        format!("{build}\n\n{body}")
    } else {
        format!("{build}\n{graphics}\n\n{body}")
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Link {
    Homepage,
    Updates,
    Issues,
    About,
}

impl Link {
    fn url(self) -> Option<&'static str> {
        match self {
            Self::Homepage => Some("https://github.com/EFour4/ModernBVE"),
            Self::Updates => Some("https://github.com/EFour4/ModernBVE/releases"),
            Self::Issues => Some("https://github.com/EFour4/ModernBVE/issues"),
            Self::About => None,
        }
    }

    pub(super) fn open(self) -> Result<()> {
        let url = self.url().context("Missing launcher link")?;
        // Only these fixed HTTPS destinations are handed to the OS. Do
        // not parse translated captions, route text or config as commands.
        let handler = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let mut child = std::process::Command::new(handler)
            .arg(url)
            .spawn()
            .with_context(|| format!("Could not open {url}"))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

// Keep launcher-specific wording separate from the read-only upstream XLIFF.
pub(super) fn caption<'a>(lang: &'a Language, key: &str, fallback: &'a str) -> &'a str {
    let translated = super::pages::term(lang, key);
    if translated != key && matches!(lang.code.as_str(), "zh-HK" | "zh-TW" | "ja-JP" | "en-US") {
        return super::pages::sidebar(lang, key).unwrap_or(fallback);
    }
    if lang.code.eq_ignore_ascii_case("zh-HK") {
        match key {
            "panel.controls" => return "個人化設定",
            "controls.title" => return "自定義控制",
            "panel.close" => return "結束",
            "panel.reportbug" => return "報告問題",
            "panel.about" => return "關於",
            _ => {}
        }
    }
    let alias = match key {
        "panel.controls" => "section.controls",
        "panel.reportbug" => "panel.report",
        "panel.homepage" => "panel.visit",
        _ => key,
    };
    tr(lang, alias, tr(lang, key, fallback))
}

/// Standalone UI state for the independent native OS About window
/// (matching OpenBVE `FormAbout` in `formAbout.Designer.cs` / `formAbout.cs`).
pub(crate) struct AboutView {
    lang: Language,
    graphics: String,
    description: String,
    licenses: String,
    desc_box: text::SelectableText,
    license_box: text::SelectableText,
    active_box: Option<u8>,
    context: Option<(u8, text::ContextMenu)>,
    context_hits: Vec<(Rect, text::ContextAction)>,
    clipboard: Option<arboard::Clipboard>,
    pointer: [i32; 2],
    desc_rect: Rect,
    license_rect: Rect,
    close_rect: Rect,
    pub close_requested: bool,
}

impl AboutView {
    pub(crate) fn new(lang: Language, graphics: String) -> Self {
        let description = about_description(&lang, &graphics);
        Self {
            lang,
            graphics,
            description,
            licenses: license_document(),
            desc_box: text::SelectableText::default(),
            license_box: text::SelectableText::default(),
            active_box: Some(1),
            context: None,
            context_hits: Vec::new(),
            clipboard: None,
            pointer: [-1, -1],
            desc_rect: [0; 4],
            license_rect: [0; 4],
            close_rect: [0; 4],
            close_requested: false,
        }
    }

    pub(crate) fn title(&self) -> String {
        caption(&self.lang, "panel.about", "About").to_owned()
    }

    pub(crate) fn lang_code(&self) -> &str {
        &self.lang.code
    }

    pub(crate) fn set_language(&mut self, lang: Language) {
        self.lang = lang;
        self.description = about_description(&self.lang, &self.graphics);
        self.context = None;
    }

    pub(crate) fn has_text_focus(&self) -> bool {
        self.active_box.is_some()
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui, w: i32, h: i32) {
        ui.rect([0, 0, w, h], FACE);
        let logo = 112;
        ui.brand(12, 12, logo);
        let right_x = 12 + logo + 12;
        let right_w = (w - right_x - 12).max(120);
        ui.text(right_x, 12, crate::MODERNBVE_VERSION_DISPLAY, 16, true, INK);
        self.desc_rect = [right_x, 38, right_w, 90];
        self.desc_box.draw(
            ui,
            self.desc_rect,
            &self.description,
            self.pointer,
            text::TextBoxStyle::ABOUT_DESC,
        );

        let header_y = 136;
        let licenses_title = tr(
            &self.lang,
            "about.open_source_licenses",
            "Open Source Licenses",
        );
        ui.text(12, header_y, licenses_title, 15, true, INK);
        let licenses_header = tr(
            &self.lang,
            "about.open_source_licenses_header",
            "OpenBVE makes use of several open-source libraries, whose licenses are reproduced below:",
        )
        .replace("OpenBVE", "ModernBVE");
        label(
            ui,
            [14, header_y + 22, (w - 28).max(120), 18],
            &licenses_header,
            false,
            INK,
        );

        let box_top = header_y + 44;
        let close_w = 144;
        let close_h = 26;
        let close_y = (h - close_h - 10).max(box_top + 60);
        self.license_rect = [
            14,
            box_top,
            (w - 28).max(120),
            (close_y - box_top - 10).max(48),
        ];
        self.license_box.draw(
            ui,
            self.license_rect,
            &self.licenses,
            self.pointer,
            text::TextBoxStyle::ABOUT_LICENSES,
        );

        self.close_rect = [(w - close_w - 14).max(14), close_y, close_w, close_h];
        let close_hot = self.context.is_none() && contains(self.close_rect, self.pointer);
        ui.rounded_button(
            self.close_rect,
            if close_hot { 0xe5f1fb } else { FACE },
            if close_hot { SELECT } else { EDGE },
        );
        let close_text = tr(&self.lang, "about.close", "Close");
        let pad = ((close_w - ui.width(close_text, 12, false)) / 2).max(2);
        label(
            ui,
            [
                self.close_rect[0] + pad,
                self.close_rect[1],
                close_w - pad,
                close_h,
            ],
            close_text,
            false,
            INK,
        );

        self.context_hits.clear();
        if let Some((_, menu)) = &self.context {
            self.context_hits = menu.draw(ui, &self.lang, [w, h], self.pointer);
        }
    }

    pub(crate) fn move_to(&mut self, x: i32, y: i32) {
        self.pointer = [x, y];
        self.desc_box.mouse_move([x, y], &self.description);
        self.license_box.mouse_move([x, y], &self.licenses);
    }

    pub(crate) fn click(&mut self, x: i32, y: i32, double: bool, shift: bool) {
        self.pointer = [x, y];
        if let Some((target, _)) = self.context.take() {
            if let Some(action) = self
                .context_hits
                .iter()
                .rev()
                .find(|(r, _)| contains(*r, [x, y]))
                .map(|(_, action)| *action)
            {
                let _ = self.apply_context(target, action);
            }
            return;
        }
        if contains(self.close_rect, [x, y]) {
            self.close_requested = true;
            return;
        }
        if self
            .desc_box
            .mouse_down([x, y], double, shift, &self.description)
        {
            self.active_box = Some(0);
            self.license_box.clear_selection();
        } else if self
            .license_box
            .mouse_down([x, y], double, shift, &self.licenses)
        {
            self.active_box = Some(1);
            self.desc_box.clear_selection();
        } else {
            self.active_box = None;
            self.desc_box.clear_selection();
            self.license_box.clear_selection();
        }
    }

    pub(crate) fn right_click(&mut self, x: i32, y: i32) {
        self.pointer = [x, y];
        self.release();
        if contains(self.desc_rect, [x, y]) {
            self.active_box = Some(0);
            self.context = Some((
                0,
                text::ContextMenu::read_only(
                    self.desc_box.has_selection(&self.description),
                    !self.description.is_empty(),
                    [x, y],
                ),
            ));
        } else if contains(self.license_rect, [x, y]) {
            self.active_box = Some(1);
            self.context = Some((
                1,
                text::ContextMenu::read_only(
                    self.license_box.has_selection(&self.licenses),
                    !self.licenses.is_empty(),
                    [x, y],
                ),
            ));
        } else {
            self.context = None;
        }
    }

    pub(crate) fn release(&mut self) {
        self.desc_box.release();
        self.license_box.release();
    }

    pub(crate) fn wheel(&mut self, lines: i32) {
        self.context = None;
        if contains(self.desc_rect, self.pointer) {
            self.desc_box.wheel(lines);
        } else {
            self.license_box.wheel(lines);
        }
    }

    pub(crate) fn key(&mut self, code: KeyCode, mods: i32) {
        if code == KeyCode::Escape {
            if self.context.take().is_none() {
                self.close_requested = true;
            }
            return;
        }
        if mods & 6 == 2
            && let Some(target) = self.active_box
        {
            match code {
                KeyCode::KeyA => {
                    let _ = self.apply_context(target, text::ContextAction::SelectAll);
                }
                KeyCode::KeyC => {
                    let _ = self.apply_context(target, text::ContextAction::Copy);
                }
                _ => {}
            }
        }
    }

    fn apply_context(&mut self, target: u8, action: text::ContextAction) -> Result<()> {
        let (box_state, source) = if target == 0 {
            (&mut self.desc_box, &self.description)
        } else {
            (&mut self.license_box, &self.licenses)
        };
        match action {
            text::ContextAction::SelectAll => box_state.select_all(source),
            text::ContextAction::Copy => {
                let selected = box_state.selected_text(source);
                text::copy_text(&mut self.clipboard, selected)?;
            }
            text::ContextAction::Cut | text::ContextAction::Paste => {}
        }
        Ok(())
    }
}

impl Form {
    pub(crate) fn about_view(&self) -> AboutView {
        AboutView::new(self.lang.clone(), self.graphics.clone())
    }

    pub(crate) fn lang_clone(&self) -> Language {
        self.lang.clone()
    }

    pub(crate) fn lang_code(&self) -> &str {
        &self.lang.code
    }

    pub(super) fn version_panel(&mut self, ui: &mut Ui, h: i32) {
        let top = h - 142;
        ui.rect([0, h - 150, 158, 102], WHITE);
        ui.rect([0, top, 158, 92], 0x808080);
        label(ui, [8, top + 6, 144, 18], VERSION, false, WHITE);
        for (idx, (link, key, fallback)) in [
            (Link::Homepage, "panel.homepage", "Visit homepage"),
            (Link::Updates, "panel.updates", "Check for updates"),
            (Link::Issues, "panel.reportbug", "Report problem"),
            (Link::About, "panel.about", "About"),
        ]
        .into_iter()
        .enumerate()
        {
            let key = if link == Link::Updates
                && matches!(self.updates.state, crate::update::State::Ready(..))
            {
                "update.ready"
            } else {
                key
            };
            let text = caption(&self.lang, key, fallback).replace("OpenBVE", "ModernBVE");
            let y = top + 24 + 16 * idx as i32;
            let size = if ui.width(&text, 12, false) > 144 {
                11
            } else {
                12
            };
            let width = ui.width(&text, size, false).min(144);
            let area = [8, y, width, 16];
            let color = if contains(area, self.widgets.pointer) {
                0xffff99
            } else {
                0xffd700
            };
            ui.push(area);
            ui.text(8, y + 2, &text, size, false, color);
            ui.rect([8, y + 14, width, 1], color);
            ui.pop();
            self.widgets.hit(area, Hit::Link(link));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_triggers_standalone_about_window_with_scrollable_licenses() -> Result<()> {
        let mut form = Form::new(Options::default(), Controls::default())?;
        form.lang = pages::language("zh-HK")?;
        assert_eq!(caption(&form.lang, "panel.reportbug", ""), "報告問題");
        assert_eq!(caption(&form.lang, "panel.controls", ""), "個人化設定");
        assert_eq!(
            Link::Issues.url(),
            Some("https://github.com/EFour4/ModernBVE/issues")
        );
        let mut ui = Ui::new()?;
        ui.begin([859, 661]);
        assert!(ui.width(VERSION, 12, false) <= 144);
        form.draw(&mut ui, 859, 661)?;
        form.click(10, 661 - 142 + 76, false);
        assert!(form.about && form.about_focus);
        // Main launcher remains free and interactive while About is a separate window.
        form.draw(&mut ui, 859, 661)?;
        assert!(form.widgets.hits.iter().any(|(_, h)| *h == Hit::Close));

        let mut about = form.about_view();
        assert_eq!(about.title(), "關於");
        assert!(about.licenses.contains("BSD-2-Clause"));
        assert!(about.licenses.contains("MIT License"));
        let [w, h] = ABOUT_DEFAULT.map(|n| n as i32);
        ui.begin(ABOUT_DEFAULT);
        about.draw(&mut ui, w, h);
        // Wheel scrolling advances the license text box.
        about.move_to(about.license_rect[0] + 10, about.license_rect[1] + 10);
        about.wheel(-2);
        assert!(about.license_box.scroll > 0);
        // Right-click opens read-only context menu and Select All selects every character.
        about.right_click(about.license_rect[0] + 10, about.license_rect[1] + 10);
        assert!(about.context.is_some());
        ui.begin(ABOUT_DEFAULT);
        about.draw(&mut ui, w, h);
        let select_all = about
            .context_hits
            .iter()
            .find_map(|(r, a)| (*a == text::ContextAction::SelectAll).then_some(*r))
            .context("missing Select All in About context menu")?;
        about.click(select_all[0] + 4, select_all[1] + 4, false, false);
        assert_eq!(
            about.license_box.selected_text(&about.licenses),
            about.licenses.as_str()
        );
        // Escape closes the standalone About window.
        about.key(KeyCode::Escape, 0);
        assert!(about.close_requested);
        Ok(())
    }
}
