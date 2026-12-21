//! Editable folder boxes for formMain.Start. Keep uncommitted edits separate
//! from the folder being scanned so Escape never invalidates a preview.
use super::*;

pub(super) type LineMetrics = (Rect, Vec<(i32, usize)>, i32);

pub(super) struct Address {
    pub(super) text: String,
    anchor: usize,
    cursor: usize,
    stops: Vec<(i32, usize)>,
    scroll_x: i32,
    box_rect: Rect,
    pub(super) dragging: bool,
    pending_drag: Option<(i32, usize)>,
    preedit: String,
}

impl Address {
    pub(super) fn new(
        text: String,
        stops: Vec<(i32, usize)>,
        scroll_x: i32,
        box_rect: Rect,
    ) -> Self {
        Self {
            cursor: text.len(),
            anchor: 0,
            text,
            stops,
            scroll_x,
            box_rect,
            dragging: false,
            pending_drag: None,
            preedit: String::new(),
        }
    }
    pub(super) fn selection(&self) -> std::ops::Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }
    pub(super) fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }
    pub(super) fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
        self.pending_drag = None;
    }
    pub(super) fn replace(&mut self, value: &str) {
        let range = self.selection();
        let clean: String = value.chars().filter(|c| !c.is_control()).collect();
        self.cursor = range.start + clean.len();
        self.anchor = self.cursor;
        self.text.replace_range(range, &clean);
        self.stops.clear();
        self.pending_drag = None;
    }
    pub(super) fn apply_ime(&mut self, value: &str, commit: bool) {
        if commit {
            self.preedit.clear();
            self.replace(value);
        } else {
            self.preedit = value.to_owned();
        }
    }
    pub(super) fn click_existing(&mut self, px: i32, double: bool, shift: bool) {
        if let Some(pos) = text::nearest_stop(&self.stops, px) {
            if double {
                let (a, b) = text::word_bounds(&self.text, pos);
                self.anchor = a;
                self.cursor = b;
                self.dragging = false;
                self.pending_drag = None;
            } else if shift {
                self.cursor = pos;
                self.dragging = true;
                self.pending_drag = None;
            } else {
                self.anchor = pos;
                self.cursor = pos;
                self.dragging = true;
                self.pending_drag = None;
            }
        }
    }
    pub(super) fn begin_unfocused_click(&mut self, px: i32, double: bool) {
        if let Some(pos) = text::nearest_stop(&self.stops, px) {
            if double {
                let (a, b) = text::word_bounds(&self.text, pos);
                self.anchor = a;
                self.cursor = b;
            } else {
                // Single click without drag selects all (Explorer style),
                // while dragging immediately switches to exact character selection.
                self.dragging = true;
                self.pending_drag = Some((px, pos));
            }
        }
    }
    pub(super) fn stop_drag(&mut self) {
        self.dragging = false;
        self.pending_drag = None;
    }
    pub(super) fn context_action(
        &mut self,
        action: text::ContextAction,
        clipboard: &mut Option<arboard::Clipboard>,
    ) -> Result<()> {
        match action {
            text::ContextAction::Cut => {
                let selected = self.selected_text().to_owned();
                if !selected.is_empty() {
                    text::copy_text(clipboard, &selected)?;
                    self.replace("");
                }
            }
            text::ContextAction::Copy => {
                let selected = self.selected_text().to_owned();
                if !selected.is_empty() {
                    text::copy_text(clipboard, &selected)?;
                }
            }
            text::ContextAction::Paste => {
                let clip = text::paste_text(clipboard)?;
                self.replace(clip.lines().next().unwrap_or_default());
            }
            text::ContextAction::SelectAll => self.select_all(),
        }
        Ok(())
    }
    pub(super) fn edit(
        &mut self,
        key: KeyCode,
        text_input: &str,
        mods: i32,
        clipboard: &mut Option<arboard::Clipboard>,
    ) -> Result<()> {
        let shift = mods & 1 != 0;
        let ctrl = mods & 6 == 2;
        let selection = self.selection();
        if ctrl && key == KeyCode::KeyA {
            self.select_all();
            return Ok(());
        }
        if (ctrl && matches!(key, KeyCode::KeyV | KeyCode::KeyC | KeyCode::KeyX))
            || (shift && key == KeyCode::Insert)
        {
            let action = if matches!(key, KeyCode::KeyV | KeyCode::Insert) {
                text::ContextAction::Paste
            } else if key == KeyCode::KeyX {
                text::ContextAction::Cut
            } else {
                text::ContextAction::Copy
            };
            return self.context_action(action, clipboard);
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
                if !ctrl && text_input.chars().any(|c| !c.is_control()) {
                    self.replace(text_input);
                }
                return Ok(());
            }
        }
        if !shift {
            self.anchor = self.cursor;
        }
        self.pending_drag = None;
        Ok(())
    }
    pub(super) fn drag_to(&mut self, x: i32) {
        if !self.dragging {
            return;
        }
        let Some(pos) = text::nearest_stop(&self.stops, x) else {
            return;
        };
        if let Some((start_x, start_pos)) = self.pending_drag {
            if (x - start_x).abs() < 2 && pos == start_pos {
                return;
            }
            self.anchor = start_pos;
            self.pending_drag = None;
        }
        self.cursor = pos;
        let left = self.box_rect[0] + 4;
        let right = self.box_rect[0] + self.box_rect[2] - 4;
        if x < left {
            self.scroll_x = (self.scroll_x - 12).max(0);
        } else if x > right {
            self.scroll_x += 12;
        }
    }
    pub(super) fn draw(&mut self, ui: &mut Ui, x: i32, y: i32, w: i32) {
        let total = ui.width(&self.text, 12, false);
        let before = ui.width(&self.text[..self.cursor], 12, false);
        let preedit = ui.width(&self.preedit, 12, false);
        let max_scroll = (total + preedit - w + 2).max(0);
        if before < self.scroll_x {
            self.scroll_x = before;
        } else if before + preedit > self.scroll_x + w - 2 {
            self.scroll_x = before + preedit - w + 2;
        }
        self.scroll_x = self.scroll_x.clamp(0, max_scroll);
        let origin = x - self.scroll_x;
        let caret = origin + before;
        let range = self.selection();
        let a = origin + ui.width(&self.text[..range.start], 12, false);
        let b = origin + ui.width(&self.text[..range.end], 12, false);
        if b > a {
            ui.rect([a, y, b - a, 17], SELECT);
        }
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
    pub(super) fn draw_in(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        stops_out: &mut Vec<(i32, usize)>,
        scroll_out: &mut i32,
    ) {
        self.box_rect = rect;
        let width = (rect[2] - 8).max(4);
        ui.push([rect[0] + 4, rect[1] + 2, width, (rect[3] - 4).max(4)]);
        self.draw(ui, rect[0] + 4, rect[1] + (rect[3] - 16).max(2) / 2, width);
        ui.pop();
        ui.border(rect, SELECT);
        stops_out.clone_from(&self.stops);
        *scroll_out = self.scroll_x;
    }
}

pub(super) fn draw_static_line(
    ui: &mut Ui,
    rect: Rect,
    text: &str,
    stops_out: &mut Vec<(i32, usize)>,
    scroll_out: &mut i32,
) {
    let width = (rect[2] - 8).max(4);
    let shift = (ui.width(text, 12, false) - width).max(0);
    let origin = rect[0] + 4 - shift;
    ui.push([rect[0] + 4, rect[1] + 2, width, (rect[3] - 4).max(4)]);
    ui.text(
        origin,
        rect[1] + (rect[3] - 16).max(2) / 2,
        text,
        12,
        false,
        INK,
    );
    ui.pop();
    stops_out.clear();
    stops_out.extend(ui.text_stops(origin, text, 12, false));
    *scroll_out = shift;
}

pub(super) fn display(dir: &Path) -> String {
    dir.to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR)
}

impl Form {
    pub(super) fn location_bar(&mut self, ui: &mut Ui, i: usize, [x, y, w, h]: Rect) {
        let r = [x, y, w - 22, h];
        sunken(ui, r);
        self.widgets.hit(r, Hit::Location(i));
        self.location_rects[i] = r;
        let width = r[2] - 8;
        ui.push([x + 4, y + 2, width, h - 4]);
        if let Some(edit) = self.address.as_mut().filter(|_| self.focus == i) {
            edit.box_rect = r;
            edit.draw(ui, x + 4, y + 3, width);
            self.location_stops[i].clone_from(&edit.stops);
            self.location_scroll[i] = edit.scroll_x;
        } else {
            let text = display(&self.panes[i].dir);
            let shift = (ui.width(&text, 12, false) - width).max(0);
            let origin = x + 4 - shift;
            ui.text(origin, y + 3, &text, 12, false, INK);
            self.location_stops[i].clear();
            self.location_stops[i].extend(ui.text_stops(origin, &text, 12, false));
            self.location_scroll[i] = shift;
        }
        ui.pop();
        if self.focus == i && self.address.is_some() {
            ui.border(r, SELECT);
        }
        self.widgets
            .button(ui, [x + w - 22, y, 22, h], Hit::History(i), "▾", true);
    }
    pub(super) fn focus_address(&mut self, i: usize, select_all: bool) {
        self.panes[i].tab = 0;
        self.info_focus = None;
        if i == self.focus
            && let Some(edit) = &mut self.address
        {
            if select_all {
                edit.select_all();
            }
        } else {
            self.address = Some(Address::new(
                display(&self.panes[i].dir),
                self.location_stops[i].clone(),
                self.location_scroll[i],
                self.location_rects[i],
            ));
        }
        self.focus = i;
    }
    pub(super) fn click_address(&mut self, i: usize, double: bool, shift: bool) {
        self.panes[i].tab = 0;
        self.info_focus = None;
        let px = self.widgets.pointer[0];
        if i == self.focus
            && let Some(edit) = &mut self.address
        {
            edit.click_existing(px, double, shift);
        } else {
            let mut edit = Address::new(
                display(&self.panes[i].dir),
                self.location_stops[i].clone(),
                self.location_scroll[i],
                self.location_rects[i],
            );
            edit.begin_unfocused_click(px, double);
            self.address = Some(edit);
        }
        self.focus = i;
    }
    pub(super) fn drag_address(&mut self, x: i32) {
        if let Some(edit) = &mut self.address {
            edit.drag_to(x);
        }
    }
    pub(super) fn release_address(&mut self) {
        if let Some(edit) = &mut self.address {
            edit.dragging = false;
            edit.pending_drag = None;
        }
    }
    pub(super) fn right_click_address(&mut self, i: usize) {
        if self.focus != i || self.address.is_none() {
            self.focus_address(i, true);
        } else {
            self.info_focus = None;
            self.release_address();
        }
        let (has_sel, has_text) = self.address.as_ref().map_or((false, false), |e| {
            (!e.selection().is_empty(), !e.text.is_empty())
        });
        self.context = Some((
            ContextTarget::Address(i),
            text::ContextMenu::editable(has_sel, has_text, self.widgets.pointer),
        ));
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
        if self.page == 0 && !self.updates.dialog {
            let i = self
                .lists
                .iter()
                .position(|r| contains(*r, self.widgets.pointer))
                .unwrap_or(self.focus);
            self.go_back(i);
        }
    }
    pub fn ime_rect(&self) -> Option<Rect> {
        if self.address.is_some() {
            return self
                .widgets
                .hits
                .iter()
                .find_map(|(r, h)| (*h == Hit::Location(self.focus)).then_some(*r));
        }
        if let Some((idx, _)) = &self.folder_edit {
            return self.folder_metrics.get(idx).map(|(r, _, _)| *r);
        }
        self.packages.active_ime_rect()
    }
    pub fn ime(&mut self, text: &str, commit: bool) {
        if let Some(address) = &mut self.address {
            address.apply_ime(text, commit);
        } else if let Some((_, edit)) = &mut self.folder_edit {
            edit.apply_ime(text, commit);
        } else if let Some(edit) = &mut self.packages.create.edit {
            edit.apply_ime(text, commit);
        }
    }
    pub(super) fn info_text(&self, i: usize) -> &str {
        let pane = &self.panes[i];
        pane.detail
            .as_ref()
            .map_or(pane.error.as_str(), |d| d.text.as_str())
    }
    pub(super) fn browser_key(&mut self, code: KeyCode, text: &str, mods: i32) -> bool {
        let i = self.focus;
        if self.address.is_none()
            && let Some(info_idx) = self.info_focus
            && mods & 6 == 2
            && matches!(code, KeyCode::KeyC | KeyCode::KeyA)
        {
            let source = self.info_text(info_idx).to_owned();
            if code == KeyCode::KeyA {
                self.info_boxes[info_idx].select_all(&source);
            } else {
                let selected = self.info_boxes[info_idx].selected_text(&source).to_owned();
                if let Err(error) = text::copy_text(&mut self.clipboard, &selected) {
                    self.status = error.to_string();
                }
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
