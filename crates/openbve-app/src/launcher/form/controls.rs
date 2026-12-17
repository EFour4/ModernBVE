//! formMain.Controls.cs uses the common control configuration for display,
//! import and edits. Captured keys and typed joystick rows share the exporter.
use super::*;
use openbve_formats::interface::{Binding, ControlInput};
use std::io::Write;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum EditAction {
    Select(usize),
    Add,
    Modify,
    Remove,
    Import,
    Export,
    File(usize),
    Grab,
    Apply,
    Cancel,
    Up,
    Down,
}
#[derive(Default)]
pub(super) struct Editor {
    offset: usize,
    selected: Option<usize>,
    rows: usize,
    draft: Option<String>,
    grab: bool,
    files: Vec<PathBuf>,
    file_offset: usize,
}

impl Editor {
    fn capture_pad(&mut self, buttons: u16, axes: [f32; 6]) {
        if !self.grab {
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let name = draft.split(',').next().unwrap_or_default().trim();
        if name.is_empty() {
            return;
        }
        let choice = if let Some(n) = crate::desktop::PAD_BUTTONS
            .iter()
            .position(|mask| buttons & mask != 0)
        {
            format!("button, {n}")
        } else if let Some(n) = crate::desktop::PAD_HAT
            .iter()
            .position(|v| *v != 0 && *v == buttons & 15)
        {
            format!("hat, 0, {n}")
        } else if let Some((n, v)) = axes.iter().enumerate().find(|(_, v)| v.abs() > 0.75) {
            format!("axis, {n}, {}", v.signum() as i32)
        } else {
            return;
        };
        let option = Controls::parse(draft)
            .ok()
            .and_then(|c| c.bindings.first().map(|b| b.option))
            .unwrap_or_default();
        *draft = format!("{name}, joystick, 0, {choice}, {option}");
        self.grab = false;
    }
    pub(super) fn cancel(&mut self) {
        self.draft = None;
        self.grab = false;
        self.files.clear();
        self.file_offset = 0;
    }
    pub(super) fn scroll(&mut self, n: i32, count: usize) {
        if !self.files.is_empty() {
            self.file_offset = self
                .file_offset
                .saturating_add_signed(n as isize)
                .min(self.files.len().saturating_sub(6));
            return;
        }
        self.offset = self
            .offset
            .saturating_add_signed(n as isize)
            .min(count.saturating_sub(self.rows));
    }
    fn modify(&mut self, binding: &Binding) {
        self.cancel();
        let row = Controls {
            bindings: vec![binding.clone()],
        }
        .export();
        self.draft = row.lines().nth(1).map(str::to_owned);
    }
    fn apply(&mut self, controls: &mut Controls) -> Result<()> {
        let text = self.draft.as_deref().context("No pending edits")?;
        let mut rows = Controls::parse(text)?.bindings;
        anyhow::ensure!(rows.len() == 1, "Enter one control assignment.");
        let binding = rows.remove(0);
        anyhow::ensure!(
            !binding.command.is_empty() && !matches!(binding.input, ControlInput::Other(_)),
            "Choose keyboard or joystick."
        );
        if let Some(existing) = self.selected.and_then(|i| controls.bindings.get_mut(i)) {
            *existing = binding;
        } else {
            self.selected = Some(controls.bindings.len());
            controls.bindings.push(binding);
            self.offset = controls.bindings.len().saturating_sub(self.rows);
        }
        self.cancel();
        Ok(())
    }
    fn locate_files(&mut self) -> Result<()> {
        self.cancel();
        for dir in [asset().join("Controls"), settings()] {
            if dir.is_dir() {
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if entry.file_type()?.is_file()
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("controls"))
                    {
                        self.files.push(path);
                    }
                }
            }
        }
        self.files.sort();
        anyhow::ensure!(
            !self.files.is_empty(),
            "No .controls files in Settings or assets/Controls."
        );
        Ok(())
    }
}

fn export(controls: &Controls) -> Result<PathBuf> {
    let content = controls.export();
    anyhow::ensure!(Controls::parse(&content)? == *controls, "Invalid controls");
    let dir = settings();
    fs::create_dir_all(&dir)?;
    for i in 1..=9999 {
        let path = dir.join(format!("Custom-{i}.controls"));
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(content.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("All custom file names are in use.")
}

fn assignment(input: &ControlInput) -> (&'static str, String) {
    match input {
        ControlInput::Keyboard { key, modifiers } => {
            let mut s = String::new();
            for (bit, name) in [(1, "Shift"), (2, "Ctrl"), (4, "Alt")] {
                if modifiers & bit != 0 {
                    s.push_str(name);
                    s.push('+');
                }
            }
            s.push_str(key);
            ("icon_keyboard", s)
        }
        ControlInput::Joystick {
            device,
            component,
            element,
            direction,
        } => (
            "icon_joystick",
            format!("{device} {component} {element} {direction:+}"),
        ),
        ControlInput::Other(other) => ("icon_gamepad", other.clone()),
    }
}

impl Form {
    pub(super) fn edit(&mut self, action: EditAction, double: bool) -> Result<()> {
        use EditAction::*;
        let ed = &mut self.editor;
        let items = &mut self.controls.bindings;
        match action {
            Select(i) => {
                ed.cancel();
                ed.selected = Some(i);
                if double && let Some(b) = items.get(i) {
                    ed.modify(b);
                }
            }
            Add => {
                ed.cancel();
                ed.draft = Some(String::new());
                ed.selected = None;
            }
            Modify => {
                if let Some(b) = ed.selected.and_then(|i| items.get(i)) {
                    ed.modify(b);
                }
            }
            Remove => {
                if let Some(i) = ed.selected.take()
                    && i < items.len()
                {
                    ed.cancel();
                    items.remove(i);
                    ed.scroll(0, items.len());
                }
            }
            Import => ed.locate_files()?,
            Export => {
                let dest = export(&self.controls)?;
                self.status = format!("Saved to {}", dest.display());
            }
            File(i) => {
                let file = ed.files.get(i).context("Invalid file")?;
                let config = Controls::read(file)?;
                self.status = format!(
                    "Loaded {} bindings from {}",
                    config.bindings.len(),
                    browser::name(file)
                );
                self.controls = config;
                *ed = Editor::default();
            }
            Grab => ed.grab = true,
            Apply => ed.apply(&mut self.controls)?,
            Cancel => ed.cancel(),
            Up => ed.scroll(-1, items.len()),
            Down => ed.scroll(1, items.len()),
        }
        Ok(())
    }

    pub(super) fn editor_key(&mut self, code: KeyCode, text: &str, modifiers: i32) -> bool {
        let ed = &mut self.editor;
        if code == KeyCode::Escape && (ed.draft.is_some() || !ed.files.is_empty()) {
            ed.cancel();
            return true;
        }
        if let Some(draft) = &mut ed.draft {
            if ed.grab {
                if !matches!(
                    code,
                    KeyCode::ShiftLeft
                        | KeyCode::ShiftRight
                        | KeyCode::ControlLeft
                        | KeyCode::ControlRight
                        | KeyCode::AltLeft
                        | KeyCode::AltRight
                ) {
                    let command = draft.split(',').next().unwrap_or_default().trim();
                    let key = crate::desktop::key_name(code);
                    let option = Controls::parse(draft)
                        .ok()
                        .and_then(|o| o.bindings.first().map(|b| b.option))
                        .unwrap_or_default();
                    *draft = format!("{command}, keyboard, {key}, {modifiers}, {option}");
                    ed.grab = false;
                }
            } else if code == KeyCode::Enter {
                if let Err(e) = ed.apply(&mut self.controls) {
                    self.status = e.to_string();
                } else {
                    self.status.clear();
                }
            } else if code == KeyCode::Backspace {
                draft.pop();
            } else if code == KeyCode::Delete {
                draft.clear();
            } else if draft.len() < 512 {
                draft.extend(text.chars().filter(|c| !c.is_control()));
            }
            return true;
        }
        false
    }

    pub(super) fn controls_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        use EditAction::*;
        let lang = &self.lang;
        let ed = &mut self.editor;
        let pad = gamepad();
        let (buttons, axes) = pad.unwrap_or_default();
        ed.capture_pad(buttons, axes);
        let trc =
            |key: &str, fallback: &'static str| tr(lang, &format!("controls.{key}"), fallback);
        let x = 168;
        let width = w - x - 8;
        let bottom = h - 282;
        ed.rows = ((bottom - 66) / ROW).max(1) as usize;
        ed.scroll(0, self.controls.bindings.len());
        let bottom = 66 + ed.rows as i32 * ROW;
        column_headers(ui, [x, 40, width, bottom - 39]);
        let cols = [
            (x + 6, 185, "command", "Command"),
            (x + 191, 84, "type", "Type"),
            (x + 275, width - 503, "description", "Description"),
            (w - 236, 145, "assignment", "Assignment"),
            (w - 91, 65, "option", "Option"),
        ];
        for (left, cw, key, title) in cols {
            label(
                ui,
                [left, 40, cw - 3, 24],
                trc(&format!("list_{key}"), title),
                true,
                INK,
            );
            column_end(ui, left + cw - 4, 40);
        }
        for (i, b) in self
            .controls
            .bindings
            .iter()
            .enumerate()
            .skip(ed.offset)
            .take(ed.rows)
        {
            let y = 65 + (i - ed.offset) as i32 * ROW;
            let r = [x + 1, y, width - 20, ROW];
            self.widgets.hit(r, Hit::Edit(Select(i)));
            let color = if ed.selected == Some(i) {
                ui.rect(r, SELECT);
                WHITE
            } else {
                if contains(r, self.widgets.pointer) {
                    ui.rect(r, 0xe4f0fe);
                }
                INK
            };
            let command = b.command.to_ascii_lowercase();
            let description = tr(lang, &format!("commands.{command}"), "");
            let kind = if command.ends_with("fullaxis") {
                trc("list_type_analogfull", "Full axis")
            } else if command.ends_with("halfaxis") {
                trc("list_type_analoghalf", "Half axis")
            } else {
                trc("list_type_digital", "Digital")
            };
            let (icon, text) = assignment(&b.input);
            let option = b.option.to_string();
            for ((left, cw, key, _), text) in
                cols.into_iter()
                    .zip([&b.command[..], kind, description, &text, &option])
            {
                let offset = if key == "assignment" {
                    ui.image(&menu(icon), [left, y + 2, 16, 16]);
                    20
                } else {
                    0
                };
                label(
                    ui,
                    [left + offset, y, cw - offset - 6, ROW],
                    text,
                    false,
                    color,
                );
            }
        }
        self.widgets
            .button(ui, [w - 27, 64, 18, 20], Hit::Edit(Up), "↑", ed.offset > 0);
        self.widgets.button(
            ui,
            [w - 27, bottom - 20, 18, 20],
            Hit::Edit(Down),
            "↓",
            ed.offset + ed.rows < self.controls.bindings.len(),
        );
        let sw = (width - 24) / 5;
        for (i, (action, key, title, enabled)) in [
            (Add, "add", "Add", true),
            (Modify, "edit", "Edit", ed.selected.is_some()),
            (Remove, "remove", "Remove", ed.selected.is_some()),
            (Import, "import", "Import", true),
            (Export, "export", "Export", true),
        ]
        .into_iter()
        .enumerate()
        {
            self.widgets.button(
                ui,
                [x + i as i32 * (sw + 6), bottom + 6, sw, 26],
                Hit::Edit(action),
                trc(key, title),
                enabled,
            );
        }
        let top = bottom + 40;
        group(
            ui,
            [x, top, width, 103],
            trc("selection", "Selection"),
            SECTIONS[2].3,
        );
        if let Some(text) = &ed.draft {
            let box_rect = [x + 12, top + 24, width - 24, 25];
            ui.rect(box_rect, WHITE);
            ui.border(box_rect, SELECT);
            let offset = (ui.width(text, 14, false) - width + 42).max(0);
            ui.push(box_rect);
            ui.text(
                x + 17 - offset,
                top + 28,
                &format!("{text}|"),
                14,
                false,
                INK,
            );
            ui.pop();
            self.widgets.button(
                ui,
                [x + 12, top + 60, 162, 26],
                Hit::Edit(Grab),
                if ed.grab {
                    "Press key or move pad…"
                } else {
                    "Capture input"
                },
                true,
            );
            label(
                ui,
                [x + 182, top + 60, width - 394, 26],
                "Type a command or a .controls row. Delete clears.",
                false,
                INK,
            );
            self.widgets.button(
                ui,
                [w - 206, top + 60, 90, 26],
                Hit::Edit(Apply),
                "Apply",
                !text.is_empty(),
            );
            self.widgets.button(
                ui,
                [w - 110, top + 60, 90, 26],
                Hit::Edit(Cancel),
                "Cancel",
                true,
            );
        } else if let Some(b) = ed.selected.and_then(|i| self.controls.bindings.get(i)) {
            let (icon, text) = assignment(&b.input);
            ui.image(&menu(icon), [x + 16, top + 29, 24, 24]);
            label(
                ui,
                [x + 54, top + 24, width - 65, 27],
                &b.command,
                true,
                INK,
            );
            label(ui, [x + 54, top + 51, width - 65, 27], &text, false, INK);
        } else {
            label(
                ui,
                [x + 16, top + 31, width - 30, 36],
                "Double-click an assignment to edit it. Import from assets/Controls or Settings.",
                false,
                INK,
            );
        }
        let top = h - 121;
        bar(
            ui,
            [x, top, width, 24],
            trc("attached", "Attached joysticks"),
        );
        ui.image(&menu("icon_gamepad"), [x + 12, top + 46, 24, 24]);
        label(
            ui,
            [x + 45, top + 46, 78, 24],
            if pad.is_none() {
                "Offline"
            } else if cfg!(windows) {
                "XInput"
            } else {
                "SDL2"
            },
            true,
            INK,
        );
        let span = (width - 126) / 6;
        for (i, (name, value)) in ["LX", "LY", "RX", "RY", "LT", "RT"]
            .into_iter()
            .zip(axes)
            .enumerate()
        {
            let x = x + 120 + i as i32 * span;
            label(
                ui,
                [x, top + 34, span - 8, 21],
                &format!("{name}  {value:.2}"),
                false,
                INK,
            );
            let bg = [x, top + 61, span - 8, 16];
            ui.rect(bg, WHITE);
            let neutral = if i >= 4 { 0 } else { (span - 8) / 2 };
            let px = (value * (span - 8 - neutral) as f32) as i32;
            ui.rect([x + neutral + px.min(0), top + 61, px.abs(), 16], 0x5ca949);
            ui.rect([x + neutral, top + 61, 1, 16], INK);
            ui.border(bg, EDGE);
        }
        if !ed.files.is_empty() {
            let y = bottom + 36;
            ui.rect([x, y, width, 220], FACE);
            ui.border([x, y, width, 220], EDGE);
            bar(ui, [x + 5, y + 5, width - 10, 22], "Import .controls");
            for (n, path) in ed.files.iter().enumerate().skip(ed.file_offset).take(6) {
                let folder = if path.parent() == Some(&settings()) {
                    "Settings"
                } else {
                    "assets/Controls"
                };
                self.widgets.button(
                    ui,
                    [
                        x + 10,
                        y + 32 + 24 * (n - ed.file_offset) as i32,
                        width - 20,
                        24,
                    ],
                    Hit::Edit(File(n)),
                    &format!("{folder}/{}", browser::name(path)),
                    true,
                );
            }
            self.widgets.button(
                ui,
                [w - 112, y + 184, 92, 26],
                Hit::Edit(Cancel),
                "Cancel",
                true,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_xinput_and_export() -> Result<()> {
        let mut editor = Editor::default();
        let mut controls = Controls::parse("BRAKE_HALFAXIS, keyboard, Q, 0, 4")?;
        editor.modify(&controls.bindings[0]);
        editor.grab = true;
        editor.capture_pad(0, [0.; 6]);
        assert!(editor.grab);
        editor.capture_pad(0, [0., -0.9, 0., 0., 0., 0.]);
        editor.selected = Some(0);
        editor.apply(&mut controls)?;
        assert_eq!(
            controls,
            Controls::parse("BRAKE_HALFAXIS, joystick, 0, axis, 1, -1, 4")?
        );
        Ok(())
    }
    #[test]
    fn edits_keep_modifiers_and_joystick_options() -> Result<()> {
        let mut controls = Controls::parse("SECURITY_A1, keyboard, Y, 5, 8")?;
        let mut editor = Editor {
            selected: Some(0),
            ..Editor::default()
        };
        editor.modify(&controls.bindings[0]);
        editor.apply(&mut controls)?;
        assert_eq!(controls.bindings[0].option, 8);
        editor.selected = None;
        editor.draft = Some("BRAKE_FULLAXIS, joystick, 0, axis, 1, -1, 7".to_owned());
        editor.apply(&mut controls)?;
        assert_eq!(controls.bindings[1].option, 7);
        assert_eq!(Controls::parse(&controls.export())?, controls);
        Ok(())
    }
}
