//! formMain.Controls.cs and formMain.Designer.cs, controls panel.
//! Editing binds directly to the selected assignment; only file I/O uses CSV.
use super::*;
use crate::desktop::{PAD_BUTTONS, PAD_HAT};
use openbve_formats::interface::{Binding, ControlInput};
use std::io::Write;
mod catalog;
use catalog::{COMMANDS, KEYS};
mod view;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Combo {
    Command,
    Key,
    Device,
    Component,
    Element,
    Direction,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum EditAction {
    Select(usize),
    Add,
    Remove,
    Import,
    Export,
    Reset,
    ConfirmReset,
    Move(i32),
    File(usize),
    Grab,
    Cancel,
    Open(Combo),
    Pick(usize),
    Keyboard(bool),
    Modifier(i32),
    OptionStep(i32),
    Scroll(i32),
    Drag(i32, i32),
}
#[derive(Default)]
pub(super) struct Editor {
    offset: usize,
    selected: Option<usize>,
    rows: usize,
    drag: Option<(i32, i32)>,
    grab: bool,
    reset: bool,
    files: Vec<PathBuf>,
    file_offset: usize,
    combo: Option<Combo>,
    choices: Vec<String>,
    focus: usize,
    first: usize,
}
const POP_ROWS: usize = 10;
const COMPONENTS: [&str; 3] = ["button", "axis", "hat"];
const HATS: [&str; 8] = [
    "up",
    "upright",
    "right",
    "downright",
    "down",
    "downleft",
    "left",
    "upleft",
];

fn has_option(command: &str) -> bool {
    matches!(
        command,
        "POWER_ANY_NOTCH" | "BRAKE_ANY_NOTCH" | "REVERSER_ANY_POSITION"
    )
}
fn full(command: &str) -> bool {
    command.ends_with("_FULLAXIS")
}
fn half(command: &str) -> bool {
    command.ends_with("_HALFAXIS")
        || command.starts_with("CAMERA_MOVE_")
        || command.starts_with("CAMERA_ROTATE_")
        || command.starts_with("CAMERA_ZOOM_")
        || matches!(command, "TIMETABLE_UP" | "TIMETABLE_DOWN")
}
fn keyboard_key(name: &str) -> &str {
    match name {
        "BracketRight" => "RBracket",
        "LBracket" => "BracketLeft",
        "KeypadAdd" => "KeypadPlus",
        "KeypadSubtract" => "KeypadMinus",
        "KeypadDecimal" => "KeypadPeriod",
        "Back" => "BackSpace",
        "Grave" | "Backquote" => "Tilde",
        "Apostrophe" => "Quote",
        "IntlBackslash" => "NonUSBackSlash",
        "ContextMenu" => "Menu",
        "SuperLeft" => "WinLeft",
        "SuperRight" => "WinRight",
        key => key,
    }
}
fn joystick(component: &str, element: i32, direction: i32) -> ControlInput {
    ControlInput::Joystick {
        device: "0".into(),
        component: component.into(),
        element,
        direction,
    }
}
impl Editor {
    fn capture_pad(&mut self, binding: &mut Binding, buttons: u16, axes: [f32; 6]) {
        if !self.grab || !matches!(binding.input, ControlInput::Joystick { .. }) {
            return;
        }
        let only_axis = full(&binding.command);
        let mut captured = if !only_axis
            && let Some(n) = PAD_BUTTONS.iter().position(|mask| buttons & mask != 0)
        {
            joystick("button", n as i32, 0)
        } else if !only_axis
            && let Some(n) = PAD_HAT.iter().position(|v| *v != 0 && *v == buttons & 15)
        {
            joystick("hat", 0, n as i32)
        } else if let Some((n, v)) = axes.iter().enumerate().find(|(_, v)| v.abs() > 0.75) {
            joystick("axis", n as i32, v.signum() as i32)
        } else {
            return;
        };
        if let (
            ControlInput::Joystick { device, .. },
            ControlInput::Joystick { device: next, .. },
        ) = (&binding.input, &mut captured)
        {
            next.clone_from(device);
        }
        binding.input = captured;
        self.grab = false;
    }
    pub(super) fn cancel(&mut self) {
        self.combo = None;
        self.choices.clear();
        self.grab = false;
        self.reset = false;
        self.drag = None;
        self.files.clear();
        self.file_offset = 0;
    }
    pub(super) fn release(&mut self) {
        self.drag = None;
    }
    pub(super) fn drag_to(&mut self, y: i32, count: usize) {
        if let Some((start, travel)) = self.drag {
            let max = count.saturating_sub(self.rows);
            self.offset = (((y - start).clamp(0, travel) as f64 / f64::from(travel)) * max as f64)
                .round() as usize;
        }
    }
    pub(super) fn scroll(&mut self, n: i32, count: usize) {
        if !self.files.is_empty() {
            self.file_offset = self
                .file_offset
                .saturating_add_signed(n as isize)
                .min(self.files.len().saturating_sub(6));
        } else if self.combo.is_some() {
            self.first = self
                .first
                .saturating_add_signed(n as isize)
                .min(self.choices.len().saturating_sub(POP_ROWS));
            self.focus = self.focus.clamp(self.first, self.first + POP_ROWS - 1);
        } else {
            self.offset = self
                .offset
                .saturating_add_signed(n as isize)
                .min(count.saturating_sub(self.rows));
        }
    }
    fn select(&mut self, index: usize, count: usize) {
        self.cancel();
        if index < count {
            self.selected = Some(index);
            self.offset = self
                .offset
                .clamp((index + 1).saturating_sub(self.rows.max(1)), index);
        }
    }
    fn open(&mut self, combo: Combo, b: &Binding) {
        self.cancel();
        let (key, component, element, direction) = match &b.input {
            ControlInput::Keyboard { key, .. } => (keyboard_key(key), "", 0, 0),
            ControlInput::Joystick {
                component,
                element,
                direction,
                ..
            } => ("", component.as_str(), *element, *direction),
            _ => ("", "", 0, 0),
        };
        let (choices, active): (Vec<String>, String) = match combo {
            Combo::Command => (
                COMMANDS.iter().map(|s| (*s).to_owned()).collect(),
                b.command.clone(),
            ),
            Combo::Key => (
                KEYS.iter().map(|s| keyboard_key(s).to_owned()).collect(),
                key.into(),
            ),
            Combo::Device => (
                (0..4).map(|n| n.to_string()).collect(),
                match &b.input {
                    ControlInput::Joystick { device, .. } => device.clone(),
                    _ => String::new(),
                },
            ),
            Combo::Component => (
                COMPONENTS.iter().map(|s| (*s).to_owned()).collect(),
                component.into(),
            ),
            Combo::Element => {
                let count = match component {
                    "axis" => 6,
                    "hat" => 1,
                    _ => PAD_BUTTONS.len(),
                };
                (
                    (0..count).map(|n| n.to_string()).collect(),
                    element.to_string(),
                )
            }
            Combo::Direction => {
                let dirs = if component == "hat" {
                    (1..=8).collect()
                } else {
                    vec![-1, 1]
                };
                (
                    dirs.into_iter().map(|n| n.to_string()).collect(),
                    direction.to_string(),
                )
            }
        };
        self.focus = choices
            .iter()
            .position(|s| s.eq_ignore_ascii_case(&active))
            .unwrap_or(0);
        self.first = self
            .focus
            .saturating_sub(POP_ROWS / 2)
            .min(choices.len().saturating_sub(POP_ROWS));
        self.choices = choices;
        self.combo = Some(combo);
    }
    fn pick(&mut self, index: usize, b: &mut Binding) -> Result<()> {
        let value = self.choices.get(index).context("Missing control choice")?;
        match (self.combo, &mut b.input) {
            (Some(Combo::Command), _) => b.command.clone_from(value),
            (Some(Combo::Key), ControlInput::Keyboard { key, .. }) => key.clone_from(value),
            (Some(Combo::Device), ControlInput::Joystick { device, .. }) => {
                device.clone_from(value)
            }
            (
                Some(Combo::Component),
                ControlInput::Joystick {
                    component,
                    element,
                    direction,
                    ..
                },
            ) if component != value => {
                component.clone_from(value);
                *element = 0;
                *direction = i32::from(component != "button");
            }
            (Some(Combo::Element), ControlInput::Joystick { element, .. }) => {
                *element = value.parse()?
            }
            (Some(Combo::Direction), ControlInput::Joystick { direction, .. }) => {
                *direction = value.parse()?
            }
            _ => {}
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

impl Form {
    pub(super) fn edit(&mut self, action: EditAction, _double: bool) -> Result<()> {
        use EditAction::*;
        let ed = &mut self.editor;
        let items = &mut self.controls.bindings;
        match action {
            Select(i) => ed.select(i, items.len()),
            Add => {
                items.push(Binding {
                    command: "NONE".into(),
                    input: ControlInput::Keyboard {
                        key: "Unknown".into(),
                        modifiers: 0,
                    },
                    option: 0,
                });
                ed.select(items.len() - 1, items.len());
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
            Move(n) => {
                if let Some(i) = ed.selected
                    && let Some(j) = i.checked_add_signed(n as isize)
                    && j < items.len()
                    && i < items.len()
                {
                    items.swap(i, j);
                    ed.select(j, items.len());
                }
            }
            Reset => {
                ed.cancel();
                ed.reset = true;
            }
            ConfirmReset => {
                let mut defaults = Controls::read(&asset().join("Controls/Default.controls"))?;
                crate::ui::ensure_modern_control_defaults(&mut defaults);
                self.controls = defaults;
                *ed = Editor::default();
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
            Cancel => ed.cancel(),
            Scroll(n) => ed.scroll(n, items.len()),
            Drag(y, travel) => ed.drag = Some((self.widgets.pointer[1] - y, travel.max(1))),
            _ => {
                let Some(b) = ed.selected.and_then(|i| items.get_mut(i)) else {
                    return Ok(());
                };
                ed.grab = false;
                match action {
                    Grab => ed.grab = true,
                    Open(combo) => ed.open(combo, b),
                    Pick(i) => ed.pick(i, b)?,
                    Keyboard(true) if !matches!(b.input, ControlInput::Keyboard { .. }) => {
                        b.input = ControlInput::Keyboard {
                            key: "Unknown".into(),
                            modifiers: 0,
                        }
                    }
                    Keyboard(false) if !matches!(b.input, ControlInput::Joystick { .. }) => {
                        b.input = if half(&b.command) || full(&b.command) {
                            joystick("axis", 0, 1)
                        } else {
                            joystick("button", 0, 0)
                        }
                    }
                    Modifier(bit) => {
                        if let ControlInput::Keyboard { modifiers, .. } = &mut b.input {
                            *modifiers ^= bit;
                        }
                    }
                    OptionStep(n) if has_option(&b.command) => {
                        let limits = if b.command == "REVERSER_ANY_POSITION" {
                            (-1, 1)
                        } else {
                            (0, 100)
                        };
                        b.option = b.option.saturating_add(n).clamp(limits.0, limits.1)
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
    pub(super) fn editor_key(&mut self, code: KeyCode, text: &str, modifiers: i32) -> bool {
        let ed = &mut self.editor;
        if code == KeyCode::Escape
            && (ed.combo.is_some() || ed.grab || ed.reset || !ed.files.is_empty())
        {
            ed.cancel();
            return true;
        }
        if ed.grab {
            if !matches!(
                code,
                KeyCode::ShiftLeft
                    | KeyCode::ShiftRight
                    | KeyCode::ControlLeft
                    | KeyCode::ControlRight
                    | KeyCode::AltLeft
                    | KeyCode::AltRight
            ) && let Some(Binding {
                input:
                    ControlInput::Keyboard {
                        key,
                        modifiers: mask,
                    },
                ..
            }) = ed.selected.and_then(|i| self.controls.bindings.get_mut(i))
            {
                *key = keyboard_key(&crate::desktop::key_name(code)).into();
                *mask = modifiers;
                ed.grab = false;
            }
            return true;
        }
        if ed.reset || !ed.files.is_empty() {
            return true;
        }
        let open = ed.combo.is_some();
        let (focus, rows, count) = if open {
            (ed.focus, POP_ROWS, ed.choices.len())
        } else {
            (
                ed.selected.unwrap_or(0),
                ed.rows.max(1),
                self.controls.bindings.len(),
            )
        };
        let last = count.saturating_sub(1);
        let next = match code {
            KeyCode::ArrowUp => focus.saturating_sub(1),
            KeyCode::ArrowDown => (focus + 1).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::PageUp => focus.saturating_sub(rows),
            KeyCode::PageDown => (focus + rows).min(last),
            KeyCode::Enter if open => {
                if let Err(e) = self.edit(EditAction::Pick(focus), false) {
                    self.status = e.to_string();
                }
                return true;
            }
            _ if open && !text.is_empty() => (1..=count)
                .map(|n| (focus + n) % count)
                .find(|&n| {
                    ed.choices[n]
                        .to_ascii_lowercase()
                        .starts_with(&text.to_ascii_lowercase())
                })
                .unwrap_or(focus),
            _ => return false,
        };
        if open {
            ed.focus = next;
            ed.first = ed.first.clamp((next + 1).saturating_sub(rows), next);
        } else {
            ed.select(next, count);
        }
        true
    }
}
