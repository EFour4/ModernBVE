use super::*;
use crate::update::{self, State};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Button {
    Close,
    Releases,
    Retry,
    Download,
    Restart,
}

impl Form {
    pub(super) fn open_updates(&mut self) {
        self.release();
        self.editor.cancel();
        self.updates.dialog = true;
        if matches!(
            self.updates.state,
            State::Idle | State::Current | State::Failed
        ) {
            self.updates.check(false);
        }
    }

    pub(super) fn update_button(&mut self, b: Button) -> Result<()> {
        match b {
            Button::Close => self.updates.dialog = false,
            Button::Releases => about::Link::Updates.open()?,
            Button::Retry => self.updates.check(false),
            Button::Download => self.updates.download(),
            Button::Restart => {
                if matches!(self.updates.state, State::Ready(..)) {
                    self.updates.restart = true;
                    self.action = Some(Action::Close);
                }
            }
        }
        Ok(())
    }

    pub(super) fn update_dialog(&mut self, ui: &mut Ui, w: i32, h: i32) {
        self.widgets.hits.clear();
        let x = (w - 506) / 2;
        let y = (h - 218) / 2;
        let tr = |key| pages::term(&self.lang, key);
        ui.fill([0, 0, w, h], INK, 60);
        ui.rect([x, y, 506, 218], FACE);
        bevel(ui, [x, y, 506, 218], WHITE, 0x606060);
        bar(ui, [x + 3, y + 3, 500, 26], tr("update.title"));
        let (title, detail, primary) = match &self.updates.state {
            State::Idle | State::Checking => ("update.checking", "update.info", None),
            State::Current => (
                "update.current",
                "update.info",
                Some((Button::Retry, "update.retry")),
            ),
            State::Failed => (
                "update.failed",
                "update.retryHint",
                Some((Button::Retry, "update.retry")),
            ),
            State::Available(_) if !update::supported() => {
                ("update.available", "update.portable", None)
            }
            State::Available(_) => (
                "update.available",
                "update.manual",
                Some((Button::Download, "update.download")),
            ),
            State::Downloading => ("update.downloading", "update.info", None),
            State::Ready(..) => (
                "update.ready",
                if self.updates.on_exit() {
                    "update.auto"
                } else {
                    "update.confirm"
                },
                Some((Button::Restart, "update.restart")),
            ),
        };
        ui.text(x + 18, y + 45, tr(title), 16, true, INK);
        let mut version = String::from(crate::MODERNBVE_VERSION_DISPLAY);
        if let State::Available(next) | State::Ready(next, _) = &self.updates.state {
            version.push_str(&format!("  →  {}", next.tag));
        }
        label(ui, [x + 18, y + 73, 470, 22], &version, false, INK);
        start::paragraph(ui, [x + 18, y + 103, 470, 60], tr(detail), 0);
        let mut button = |offset, width, b, key| {
            self.widgets.button(
                ui,
                [x + offset, y + 173, width, 29],
                Hit::Update(b),
                tr(key),
                true,
            )
        };
        button(16, 141, Button::Releases, "update.releases");
        if let Some((b, key)) = primary {
            button(217, 160, b, key);
        }
        button(385, 105, Button::Close, "update.close");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_link_is_modal_and_preference_round_trips() -> Result<()> {
        let mut ui = Ui::new()?;
        let mut form = Form::new(Options::default(), Controls::default())?;
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("options.cfg");
        let index = form
            .fields
            .iter()
            .position(|field| field.key == "autoUpdate")
            .context("missing auto update")?;
        let preset = form.options.get("quality", "preset").map(str::to_owned);
        assert!(!update::enabled(&form.options));
        for code in ["en-US", "zh-HK", "zh-TW", "ja-JP"] {
            form.lang = pages::language(code)?;
            ui.begin([859, 661]);
            form.draw(&mut ui, 859, 661)?;
            let (rect, _) = form
                .widgets
                .hits
                .iter()
                .find(|(_, hit)| *hit == Hit::Link(about::Link::Updates))
                .context("launcher link")?;
            form.updates.state = State::Checking;
            form.click(rect[0] + 2, rect[1] + 2, false);
            assert!(form.updates.dialog);
            form.updates.state = State::Current;
            form.draw(&mut ui, 859, 661)?;
            assert!(
                form.widgets
                    .hits
                    .iter()
                    .all(|(_, hit)| matches!(hit, Hit::Update(_)))
            );
            assert!(
                form.widgets
                    .hits
                    .iter()
                    .any(|(_, hit)| *hit == Hit::Update(Button::Retry))
            );
            form.key(KeyCode::Escape, "", 0);
            assert!(!form.updates.dialog && form.action.is_none());
        }
        for value in ["true", "false"] {
            form.select_setting(index, value)?;
            form.options.save(&path)?;
            let saved = Options::read(&path)?;
            assert_eq!(update::enabled(&saved), value == "true");
            assert_eq!(saved.get("quality", "preset"), preset.as_deref());
        }
        Ok(())
    }
}
