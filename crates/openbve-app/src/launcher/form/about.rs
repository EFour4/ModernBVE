//! formMain.Designer.cs panelInfo and formAbout.cs, drawn in the launcher.
use super::*;

const VERSION: &str = "v1.14.1.4rs-b4 HF1 64-bit";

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

impl Form {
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

    pub(super) fn about_dialog(&mut self, ui: &mut Ui, w: i32, h: i32) {
        self.widgets.hits.clear();
        let x = (w - 508) / 2;
        let y = (h - 250) / 2;
        let r = [x, y, 508, 250];
        ui.fill([x + 4, y + 4, 508, 250], INK, 56);
        ui.rect(r, FACE);
        bevel(ui, r, WHITE, 0x606060);
        bar(
            ui,
            [x + 3, y + 3, 502, 25],
            caption(&self.lang, "panel.about", "About"),
        );
        ui.brand(x + 16, y + 45, 64);
        ui.text(
            x + 94,
            y + 46,
            crate::MODERNBVE_VERSION_DISPLAY,
            16,
            true,
            INK,
        );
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
        label(ui, [x + 94, y + 70, 398, 18], &build, false, INK);
        label(ui, [x + 94, y + 91, 398, 18], &self.graphics, false, INK);
        let hk = self.lang.code.eq_ignore_ascii_case("zh-HK");
        let lines = if hk {
            [
                "ModernBVE 以原版 OpenBVE v1.14.1.4 原始碼作為開發參考。",
                "版權所有 © 2026 ModernBVE 貢獻者。感謝 OpenBVE 及 Studio 貢獻者。",
                "授權聲明請參閱 LICENSE、LICENSE-OpenBVE-BSD 及 LICENSE-Studio-MIT。",
            ]
        } else {
            [
                "ModernBVE uses the original OpenBVE v1.14.1.4 source code as a reference.",
                "© 2026 ModernBVE contributors. With thanks to OpenBVE and Studio contributors.",
                "See LICENSE, LICENSE-OpenBVE-BSD and LICENSE-Studio-MIT for notices.",
            ]
        };
        for (i, line) in lines.iter().enumerate() {
            label(
                ui,
                [x + 16, y + 125 + 21 * i as i32, 476, 20],
                line,
                false,
                INK,
            );
        }
        self.widgets.button(
            ui,
            [x + 398, y + 207, 94, 28],
            Hit::DismissAbout,
            tr(&self.lang, "about.close", "Close"),
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_sidebar_and_modal_own_their_hit_areas() -> Result<()> {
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
        assert!(form.about);
        form.draw(&mut ui, 859, 661)?;
        form.click(12, 640, false);
        assert!(form.action.is_none() && form.about);
        form.key(KeyCode::Escape, "", 0);
        assert!(!form.about && form.action.is_none());
        Ok(())
    }
}
