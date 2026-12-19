//! Editable folder boxes for formMain.Start. Keep uncommitted edits separate
//! from the folder being scanned so Escape never invalidates a preview.
use super::*;

pub(super) struct Address {
    text: String,
    anchor: usize,
    cursor: usize,
    stops: Vec<(i32, usize)>,
    preedit: String,
}

impl Address {
    fn new(text: String) -> Self {
        Self {
            cursor: text.len(),
            anchor: 0,
            text,
            stops: vec![],
            preedit: String::new(),
        }
    }
    fn selection(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    fn replace(&mut self, value: &str) {
        let range = self.selection();
        let clean: String = value.chars().filter(|c| !c.is_control()).collect();
        self.cursor = range.start + clean.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &clean);
        self.stops.clear();
    }
    fn edit(
        &mut self,
        key: KeyCode,
        text: &str,
        mods: i32,
        clipboard: &mut Option<arboard::Clipboard>,
    ) -> Result<()> {
        let shift = mods & 1 != 0;
        let ctrl = mods & 6 == 2;
        let selection = self.selection();
        if ctrl && key == KeyCode::KeyA {
            self.anchor = 0;
            self.cursor = self.text.len();
            return Ok(());
        }
        if (ctrl && matches!(key, KeyCode::KeyV | KeyCode::KeyC | KeyCode::KeyX))
            || (shift && key == KeyCode::Insert)
        {
            if clipboard.is_none() {
                *clipboard = Some(arboard::Clipboard::new()?);
            }
            let clip = clipboard.as_mut().context("Clipboard unavailable")?;
            if matches!(key, KeyCode::KeyV | KeyCode::Insert) {
                self.replace(clip.get_text()?.lines().next().unwrap_or_default());
            } else if !selection.is_empty() {
                clip.set_text(self.text[selection].to_owned())?;
                if key == KeyCode::KeyX {
                    self.replace("");
                }
            }
            return Ok(());
        }
        let left = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let right = self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match key {
            KeyCode::ArrowLeft => {
                self.cursor = if !shift && !selection.is_empty() {
                    selection.start
                } else {
                    left
                }
            }
            KeyCode::ArrowRight => {
                self.cursor = if !shift && !selection.is_empty() {
                    selection.end
                } else {
                    right
                }
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            KeyCode::Backspace | KeyCode::Delete => {
                if selection.is_empty() {
                    self.anchor = if key == KeyCode::Backspace {
                        left
                    } else {
                        right
                    };
                }
                self.replace("");
            }
            _ => {
                if !ctrl && text.chars().any(|c| !c.is_control()) {
                    self.replace(text);
                }
                return Ok(());
            }
        }
        if !shift {
            self.anchor = self.cursor;
        }
        Ok(())
    }
    fn draw(&mut self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        let before = ui.width(&self.text[..self.cursor], 12, false);
        let preedit = ui.width(&self.preedit, 12, false);
        let origin = x - (before + preedit - w + 1).max(0);
        let caret = origin + before;
        let range = self.selection();
        let a = origin + ui.width(&self.text[..range.start], 12, false);
        let b = origin + ui.width(&self.text[..range.end], 12, false);
        ui.rect([a, y, b - a, 17], SELECT);
        ui.text(origin, y, &self.text[..range.start], 12, false, INK);
        ui.text(a, y, &self.text[range.clone()], 12, false, WHITE);
        ui.text(b + preedit, y, &self.text[range.end..], 12, false, INK);
        if !self.preedit.is_empty() {
            ui.text(caret, y, &self.preedit, 12, false, INK);
            ui.rect([caret, y + 16, preedit, 1], INK);
        }
        ui.rect([caret + preedit, y, 1, 16], INK);
        self.stops.clear();
        self.stops
            .extend(ui.text_stops(origin, &self.text, 12, false));
    }
}

fn display(dir: &Path) -> String {
    dir.to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR)
}

impl Form {
    pub(super) fn location_bar(&mut self, ui: &mut Ui, i: usize, [x, y, w, h]: Rect) {
        let pane = &self.panes[i];
        let r = [x, y, w - 22, h];
        sunken(ui, r);
        self.widgets.hit(r, Hit::Location(i));
        let width = r[2] - 8;
        ui.push([x + 4, y + 2, width, h - 4]);
        if let Some(edit) = self.address.as_mut().filter(|_| self.focus == i) {
            edit.draw(ui, x + 4, y + 3, width);
        } else {
            let text = display(&pane.dir);
            let shift = (ui.width(&text, 12, false) - width).max(0);
            ui.text(x + 4 - shift, y + 3, &text, 12, false, INK);
        }
        ui.pop();
        if self.focus == i && self.address.is_some() {
            ui.border(r, SELECT);
        }
        self.widgets
            .button(ui, [x + w - 22, y, 22, h], Hit::History(i), "▾", true);
    }
    pub(super) fn focus_address(&mut self, i: usize, all: bool) {
        self.panes[i].tab = 0;
        if i == self.focus
            && let Some(edit) = &mut self.address
        {
            if all {
                edit.anchor = 0;
                edit.cursor = edit.text.len();
            } else if let Some(&(_, pos)) = edit
                .stops
                .iter()
                .min_by_key(|(x, _)| (x - self.widgets.pointer[0]).abs())
            {
                edit.cursor = pos;
                edit.anchor = pos;
            }
        } else {
            self.address = Some(Address::new(display(&self.panes[i].dir)));
        }
        self.focus = i;
    }
    fn prepare_navigation(&mut self, i: usize) {
        self.focus = i;
        self.address = None;
        self.status.clear();
        if i == 1 {
            self.default_train = false;
        } else if self.default_train {
            self.panes[1].clear_selection();
        }
    }
    pub(super) fn navigate(&mut self, i: usize, path: PathBuf, typed: bool) {
        self.prepare_navigation(i);
        self.panes[i].navigate(path, typed);
    }
    pub(super) fn go_up(&mut self, i: usize) {
        if let Some(path) = browser::parent(&self.panes[i].dir) {
            self.navigate(i, path, false);
        }
    }
    pub(super) fn go_back(&mut self, i: usize) {
        if self.panes[i].can_back() {
            self.prepare_navigation(i);
            self.panes[i].back();
        }
    }
    pub fn mouse_back(&mut self) {
        if self.page == 0 && !self.about && !self.updates.dialog {
            let i = self
                .lists
                .iter()
                .position(|r| contains(*r, self.widgets.pointer))
                .unwrap_or(self.focus);
            self.go_back(i);
        }
    }
    pub fn ime_rect(&self) -> Option<Rect> {
        self.address.as_ref()?;
        self.widgets
            .hits
            .iter()
            .find_map(|(r, h)| (*h == Hit::Location(self.focus)).then_some(*r))
    }
    pub fn ime(&mut self, text: &str, commit: bool) {
        if let Some(address) = &mut self.address {
            if commit {
                address.preedit.clear();
                address.replace(text);
            } else {
                address.preedit = text.to_owned();
            }
        }
    }
    pub(super) fn detail_text(&self, i: usize) -> Option<String> {
        let pane = &self.panes[i];
        let mut text = pane.selected.as_ref()?.display().to_string();
        let info = pane
            .detail
            .as_ref()
            .map_or(pane.error.as_str(), |d| d.text.as_str());
        if !info.is_empty() {
            text.push_str("\r\n");
            text.push_str(info);
        }
        Some(text)
    }
    pub(super) fn copy_details(&mut self, i: usize) -> Result<()> {
        self.focus = i;
        if let Some(text) = self.detail_text(i) {
            if self.clipboard.is_none() {
                self.clipboard = Some(arboard::Clipboard::new()?);
            }
            self.clipboard
                .as_mut()
                .context("Clipboard unavailable")?
                .set_text(text)?;
        }
        Ok(())
    }
    pub(super) fn browser_key(&mut self, code: KeyCode, text: &str, mods: i32) -> bool {
        let i = self.focus;
        if self.address.is_none() && code == KeyCode::KeyC && mods & 6 == 2 {
            if let Err(error) = self.copy_details(i) {
                self.status = error.to_string();
            }
        } else if code == KeyCode::KeyL && mods & 6 == 2 {
            self.focus_address(i, true);
        } else if code == KeyCode::ArrowLeft && mods & 4 != 0 {
            self.go_back(i);
        } else if (code == KeyCode::ArrowUp && mods & 4 != 0)
            || (code == KeyCode::Backspace && self.address.is_none() && self.panes[i].tab == 0)
        {
            self.go_up(i);
        } else if self.address.is_none()
            && matches!(code, KeyCode::Enter | KeyCode::NumpadEnter)
            && let Some(item) = self.panes[i]
                .highlighted
                .and_then(|j| self.panes[i].items().get(j))
                .cloned()
        {
            if item.folder {
                self.navigate(i, item.path, false);
            } else {
                self.panes[i].select_saved(item.path, &self.options, i == 1);
            }
        } else if self.address.is_none() && matches!(code, KeyCode::ArrowUp | KeyCode::ArrowDown) {
            let p = &mut self.panes[i];
            let count = p.items().len();
            if count > 0 {
                let index = p
                    .highlighted
                    .map_or(p.offset, |j| {
                        j.saturating_add_signed(if code == KeyCode::ArrowUp { -1 } else { 1 })
                    })
                    .min(count - 1);
                p.highlighted = Some(index);
                let rows = (self.lists[i][3] / ROW).max(1) as usize;
                p.offset = p.offset.min(index).max((index + 1).saturating_sub(rows));
            }
        } else if code == KeyCode::Tab {
            self.focus_address(1 - i, true);
        } else if let Some(edit) = &mut self.address {
            match code {
                KeyCode::Escape => self.address = None,
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    let input = edit.text.trim().trim_matches('"');
                    let mut path = PathBuf::from(input);
                    if cfg!(windows) && input.len() == 2 && input.ends_with(':') {
                        path.push(r"\");
                    }
                    if input.is_empty() {
                        if !cfg!(windows) {
                            path = PathBuf::from("/");
                        }
                    } else if !path.is_absolute() {
                        path = self.panes[i].dir.join(path);
                    }
                    match if path.as_os_str().is_empty() {
                        Ok(path)
                    } else {
                        std::path::absolute(path)
                    } {
                        Ok(path) => self.navigate(i, path, true),
                        Err(e) => self.status = e.to_string(),
                    }
                }
                _ => {
                    if let Err(e) = edit.edit(code, text, mods, &mut self.clipboard) {
                        self.status = e.to_string();
                    }
                }
            }
        } else {
            return false;
        }
        true
    }
}
