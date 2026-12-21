use super::*;
use EditAction::*;
const OFF: u32 = 0x858585;

fn t<'a>(l: &'a Language, id: &str, default: &'a str) -> &'a str {
    if l.code.eq_ignore_ascii_case("zh-HK") {
        match id {
            "list_type" => return "模式",
            "list_type_digital" => return "數位",
            "list_type_analoghalf" => return "類比 (半軸)",
            "list_type_analogfull" => return "類比 (全軸)",
            "list_description" => return "說明",
            "remove" => return "移除控制",
            "import" => return "匯入...",
            "export" => return "匯出...",
            "reset" => return "重設為預設值",
            "selection_joystick_assignment" => return "指定位置：",
            "selection_command_option" => return "Command Option:",
            "attached" => return "已找到操縱桿",
            "assignment_separator" => return ", ",
            _ => {}
        }
    }
    tr(l, &format!("controls.{id}"), default)
}
fn key_label(l: &Language, raw: &str) -> String {
    let key = keyboard_key(raw);
    let id = match key {
        "RBracket" => "rightbracket",
        "BracketLeft" => "leftbracket",
        "ShiftLeft" => "lshift",
        "ShiftRight" => "rshift",
        "ControlLeft" => "lctrl",
        "ControlRight" => "rctrl",
        "AltLeft" => "lalt",
        "AltRight" => "ralt",
        "WinLeft" => "lsuper",
        "WinRight" => "rsuper",
        "PrintScreen" => "print",
        "KeypadPlus" => "kp_plus",
        "KeypadMinus" => "kp_minus",
        "KeypadDivide" => "kp_divide",
        "KeypadMultiply" => "kp_multiply",
        "KeypadEnter" => "kp_enter",
        "KeypadPeriod" => "kp_period",
        k if k.starts_with("Keypad") => return tr(l, &format!("keys.kp{}", &k[6..]), k).into(),
        k => k.strip_prefix("Number").unwrap_or(k),
    };
    let text = tr(l, &format!("keys.{}", id.to_ascii_lowercase()), key);
    let punctuation = match id {
        "leftbracket" => ("Left bracket", "["),
        "rightbracket" => ("Right bracket", "]"),
        _ if key == "Comma" => ("Comma", ","),
        _ if key == "Period" => ("Period", "."),
        _ if key == "Slash" => ("Slash", "/"),
        _ if key == "Semicolon" => ("Semicolon", ";"),
        _ if key == "Minus" => ("Minus", "-"),
        _ if key == "Plus" => ("Plus", "+"),
        _ => return text.into(),
    };
    if text == punctuation.1 || text == punctuation.0 || text == key {
        format!("{} ({})", punctuation.0, punctuation.1)
    } else {
        text.into()
    }
}
fn description<'a>(l: &'a Language, name: &'a str) -> &'a str {
    let zh = l.code.eq_ignore_ascii_case("zh-HK") || l.code.eq_ignore_ascii_case("zh-TW");
    let ja = l.code.eq_ignore_ascii_case("ja-JP");
    match name {
        "HEADLIGHT_TOGGLE" => {
            if zh {
                return "切換列車前照燈（開／關）";
            }
            if ja {
                return "列車前照灯のオン／オフ";
            }
            return "Toggle train headlights (On / Off)";
        }
        "HEADLIGHT_BEAM" => {
            if zh {
                return "切換前照燈遠近（近光燈／遠光燈）";
            }
            if ja {
                return "前照灯ビーム切替（ロー／ハイ）";
            }
            return "Switch headlight beam (Low / High)";
        }
        _ => {}
    }
    tr(l, &format!("commands.{}", name.to_ascii_lowercase()), name)
}
fn direction_label(l: &Language, component: &str, n: i32) -> String {
    let key = if component == "hat" {
        format!(
            "hat_{}",
            HATS.get(n.saturating_sub(1) as usize).unwrap_or(&"invalid")
        )
    } else {
        format!(
            "axis_{}",
            match n {
                1 => "positive",
                -1 => "negative",
                _ => "invalid",
            }
        )
    };
    t(l, &format!("assignment_joystick_{key}"), &n.to_string()).into()
}
fn component_label(l: &Language, component: &str, n: i32) -> String {
    t(l, &format!("assignment_joystick_{component}"), component)
        .replace("[index]", &n.saturating_add(1).to_string())
        .trim()
        .to_owned()
}
fn assignment(l: &Language, input: &ControlInput) -> String {
    let sep = t(l, "assignment_separator", ", ");
    match input {
        ControlInput::Keyboard { key, modifiers } => {
            let mut s = format!("{}{sep}", t(l, "assignment_keyboard", "Keyboard"));
            for (mask, id, name) in [
                (1, "shift", "Shift + "),
                (2, "ctrl", "Ctrl + "),
                (4, "alt", "Alt + "),
            ] {
                if modifiers & mask != 0 {
                    s.push_str(t(l, &format!("assignment_keyboard_{id}"), name));
                }
            }
            s.push_str(&key_label(l, key));
            s
        }
        ControlInput::Joystick {
            device,
            component,
            element,
            direction,
        } => {
            let index = if device.eq_ignore_ascii_case("xinput") {
                "1".to_owned()
            } else {
                device
                    .parse::<usize>()
                    .map_or_else(|_| device.clone(), |v| v.saturating_add(1).to_string())
            };
            let pad = t(l, "assignment_joystick", "Joystick [index]").replace("[index]", &index);
            let mut s = format!("{pad}{sep}{}", component_label(l, component, *element));
            if component != "button" {
                s.push_str(sep);
                s.push_str(&direction_label(l, component, *direction));
            }
            s
        }
        ControlInput::Other(s) => s.clone(),
    }
}

impl Widgets {
    fn control_combo(&mut self, ui: &mut Ui, r: Rect, combo: Combo, text: &str, on: bool) {
        let [x, y, w, h] = r;
        sunken(ui, r);
        if on {
            self.hit(r, Hit::Edit(Open(combo)));
        } else {
            ui.rect([x + 2, y + 2, w - 4, h - 4], FACE);
        }
        let color = if on { INK } else { OFF };
        label(ui, [x + 4, y, w - 23, h], text, false, color);
        let arrow = [x + w - 19, y + 2, 17, h - 4];
        ui.rect(arrow, FACE);
        bevel(ui, arrow, WHITE, EDGE);
        for i in 0..4 {
            ui.rect([x + w - 14 + i, y + h / 2 - 2 + i, 7 - i * 2, 1], color);
        }
    }
    fn marker(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        action: EditAction,
        text: &str,
        checked: bool,
        on: bool,
    ) {
        let [x, y, w, h] = r;
        let y = y + (h - 13) / 2;
        let color = if on { INK } else { OFF };
        let bg = if on {
            self.hit(r, Hit::Edit(action));
            WHITE
        } else {
            FACE
        };
        if matches!(action, Keyboard(_)) {
            for i in 0..13 {
                let radius = ((42 - (6 - i) * (6 - i)) as f32).sqrt() as i32;
                ui.rect([x + 6 - radius, y + i, 1 + 2 * radius, 1], EDGE);
                if i != 0 && i != 12 {
                    ui.rect([x + 7 - radius, y + i, 2 * radius - 1, 1], bg);
                }
            }
            if checked {
                ui.rect([x + 4, y + 4, 5, 5], color);
            }
        } else {
            ui.rect([x, y, 13, 13], bg);
            ui.border([x, y, 13, 13], EDGE);
            if checked {
                ui.line([x + 2, y + 6], [x + 5, y + 10], color);
                ui.line([x + 5, y + 10], [x + 11, y + 2], color);
            }
        }
        label(ui, [x + 17, y - 3, w - 17, 19], text, false, color);
    }
}
impl Form {
    fn controls_list(&mut self, ui: &mut Ui, w: i32, bottom: i32) {
        let l = &self.lang;
        let ed = &mut self.editor;
        let count = self.controls.bindings.len();
        ed.rows = ((bottom - 67) / ROW).max(1) as usize;
        ed.offset = ed.offset.min(count.saturating_sub(ed.rows));
        let x = 168;
        let width = w - x - 8;
        let cmd = (width / 4).clamp(186, 244);
        let assignment_width = (width / 4).clamp(178, 284);
        let mode = (width / 9).clamp(78, 112);
        let cols = [
            (x + 5, cmd, "command", "Command"),
            (x + 5 + cmd, mode, "type", "Type"),
            (
                x + 5 + cmd + mode,
                width - cmd - mode - assignment_width - 24,
                "description",
                "Description",
            ),
            (
                x + width - assignment_width - 19,
                assignment_width,
                "assignment",
                "Assignment",
            ),
        ];
        column_headers(ui, [x, 40, width, bottom - 40]);
        for (left, cw, id, default) in cols {
            label(
                ui,
                [left, 41, cw - 5, 23],
                t(l, &format!("list_{id}"), default),
                false,
                INK,
            );
            column_end(ui, left + cw - 3, 40);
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
            let r = [x + 2, y, width - 21, ROW];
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
            let kind = if full(&b.command) {
                t(l, "list_type_analogfull", "Analog (full axis)")
            } else if half(&b.command) {
                t(l, "list_type_analoghalf", "Analog (half axis)")
            } else {
                t(l, "list_type_digital", "Digital")
            };
            let icon = match b.input {
                ControlInput::Keyboard { .. } => "icon_keyboard",
                ControlInput::Joystick { .. } if half(&b.command) || full(&b.command) => {
                    "icon_joystick"
                }
                _ => "icon_gamepad",
            };
            ui.image(&menu(icon), [x + 4, y, 16, 16]);
            let input = assignment(l, &b.input);
            for ((left, cw, id, _), text) in
                cols.into_iter()
                    .zip([b.command.as_str(), kind, description(l, &b.command), &input])
            {
                let inset = if id == "command" { 19 } else { 0 };
                label(
                    ui,
                    [left + inset, y, cw - inset - 5, ROW],
                    text,
                    false,
                    color,
                );
            }
        }
        let x = w - 27;
        self.widgets.button(
            ui,
            [x, 64, 17, 17],
            Hit::Edit(Scroll(-1)),
            "▲",
            ed.offset > 0,
        );
        let max = count.saturating_sub(ed.rows);
        self.widgets.button(
            ui,
            [x, bottom - 19, 17, 17],
            Hit::Edit(Scroll(1)),
            "▼",
            ed.offset < max,
        );
        let height = bottom - 100;
        ui.rect([x, 81, 17, height], FACE);
        if max > 0 && height > 1 {
            let thumb = (height * ed.rows as i32 / count as i32).clamp(15.min(height), height);
            let travel = height - thumb;
            let offset = (ed.offset as f64 * travel as f64 / max as f64).round() as i32;
            let r = [x, 81 + offset, 17, thumb];
            self.widgets
                .hit([x, 81, 17, offset], Hit::Edit(Scroll(-(ed.rows as i32))));
            self.widgets.hit(
                [x, 81 + offset + thumb, 17, travel - offset],
                Hit::Edit(Scroll(ed.rows as i32)),
            );
            self.widgets.hit(r, Hit::Edit(Drag(offset, travel)));
            ui.rect(
                r,
                if ed.drag.is_some() {
                    0x888888
                } else {
                    0xbebebe
                },
            );
            bevel(ui, r, WHITE, EDGE);
        }
    }

    fn binding_panel(&mut self, ui: &mut Ui, w: i32, top: i32) {
        use Combo::*;
        let l = &self.lang;
        let x = 168;
        let width = w - x - 8;
        let b = self
            .editor
            .selected
            .and_then(|i| self.controls.bindings.get(i));
        let enabled = b.is_some();
        let input = b.map(|b| &b.input);
        let keyboard = matches!(input, Some(ControlInput::Keyboard { .. }));
        let pad = matches!(input, Some(ControlInput::Joystick { .. }));
        let ink = |on| if on { INK } else { OFF };
        let cmd = b.map_or(String::new(), |b| {
            format!("{} - {}", b.command, description(l, &b.command))
        });
        group(
            ui,
            [x, top, width, 128],
            t(l, "selection", "Currently selected command"),
            SECTIONS[2].3,
        );
        label(
            ui,
            [x + 8, top + 21, 80, 21],
            t(l, "selection_command", "Command:"),
            false,
            ink(enabled),
        );
        let middle = x + 266;
        let right = x + width - (width / 3).clamp(180, 316);
        let command_rect = [x + 88, top + 21, width - 96, 21];
        let key_rect = [x + 88, top + 72, 168, 21];
        let element_rect = [middle, top + 94, 48, 21];
        let device_rect = [middle + 88, top + 46, right - middle - 94, 21];
        let component_rect = [middle + 62, top + 71, right - middle - 68, 21];
        let direction_rect = [middle + 51, top + 94, right - middle - 57, 21];
        let wid = &mut self.widgets;
        wid.control_combo(ui, command_rect, Command, &cmd, enabled);
        wid.marker(
            ui,
            [x + 8, top + 46, 246, 23],
            Keyboard(true),
            t(l, "selection_keyboard", "Keyboard:"),
            keyboard,
            enabled,
        );
        wid.marker(
            ui,
            [middle, top + 46, 88, 23],
            Keyboard(false),
            t(l, "selection_joystick", "Joystick:"),
            pad,
            enabled,
        );
        let device_label = match input {
            Some(ControlInput::Joystick { device, .. }) => {
                pad_name(device_index(device).unwrap_or_default())
            }
            _ => String::new(),
        };
        wid.control_combo(ui, device_rect, Device, &device_label, pad);
        label(
            ui,
            [x + 8, top + 72, 80, 21],
            t(l, "selection_keyboard_key", "Key:"),
            false,
            ink(keyboard),
        );
        let (key, mods) = if let Some(ControlInput::Keyboard { key, modifiers }) = input {
            (key_label(l, key), *modifiers)
        } else {
            (String::new(), 0)
        };
        wid.control_combo(ui, key_rect, Key, &key, keyboard);
        label(
            ui,
            [x + 8, top + 95, 80, 21],
            t(l, "selection_keyboard_modifiers", "Modifiers:"),
            false,
            ink(keyboard),
        );
        for (i, name) in ["Shift", "Ctrl", "Alt"].into_iter().enumerate() {
            let mask = 1 << i;
            let title = t(
                l,
                &format!("selection_keyboard_modifiers_{}", name.to_ascii_lowercase()),
                name,
            );
            wid.marker(
                ui,
                [x + 88 + i as i32 * 56, top + 95, 56, 21],
                Modifier(mask),
                title,
                mods & mask != 0,
                keyboard,
            );
        }
        label(
            ui,
            [middle, top + 71, 60, 21],
            t(l, "selection_joystick_assignment", "Input:"),
            false,
            ink(pad),
        );
        let (component, index, direction) = if let Some(ControlInput::Joystick {
            component,
            element,
            direction,
            ..
        }) = input
        {
            (
                component.as_str(),
                element.saturating_add(1).to_string(),
                direction_label(l, component, *direction),
            )
        } else {
            ("button", String::new(), String::new())
        };
        let title = if pad {
            component_label(l, component, 0)
                .trim_end_matches('1')
                .trim()
                .to_owned()
        } else {
            String::new()
        };
        wid.control_combo(ui, component_rect, Component, &title, pad);
        wid.control_combo(ui, element_rect, Element, &index, pad && component != "hat");
        wid.control_combo(
            ui,
            direction_rect,
            Direction,
            if component == "button" {
                ""
            } else {
                &direction
            },
            pad && component != "button",
        );
        let option = b.is_some_and(|b| has_option(&b.command));
        label(
            ui,
            [right, top + 48, 120, 20],
            t(l, "selection_command_option", "Command Option:"),
            false,
            ink(option),
        );
        let nx = right + 120;
        sunken(ui, [nx, top + 48, 54, 20]);
        label(
            ui,
            [nx + 4, top + 48, 30, 20],
            &b.map_or(0, |b| b.option).to_string(),
            false,
            ink(option),
        );
        for (dy, n) in [(0, 1), (10, -1)] {
            let r = [nx + 36, top + 48 + dy, 18, 10];
            ui.rect(r, FACE);
            bevel(ui, r, WHITE, EDGE);
            for i in 0..4 {
                ui.rect(
                    [
                        nx + 41 + i,
                        r[1] + if n > 0 { 6 - i } else { i + 3 },
                        7 - i * 2,
                        1,
                    ],
                    ink(option),
                );
            }
            if option {
                wid.hit(r, Hit::Edit(OptionStep(n)));
            }
        }
        let grab = [right, top + 72, x + width - right - 8, 48];
        sunken(ui, grab);
        if enabled {
            wid.hit(grab, Hit::Edit(Grab));
        }
        if self.editor.grab {
            ui.rect([right + 2, top + 74, grab[2] - 4, 44], 0x87cefa);
        }
        let note = match (pad, self.editor.grab) {
            (false, false) => t(
                l,
                "selection_keyboard_assignment_grab",
                "Click to assign a key.",
            ),
            (false, true) => t(l, "selection_keyboard_assignment_grabbing", "Press a key…"),
            (true, false) => t(
                l,
                "selection_joystick_assignment_grab",
                "Click to detect a controller input.",
            ),
            (true, true) if b.is_some_and(|b| full(&b.command)) => t(
                l,
                "selection_joystick_assignment_grab_fullaxis",
                "Move the axis in the positive direction…",
            ),
            (true, true) => t(
                l,
                "selection_joystick_assignment_grab_normal",
                "Press a button or move an axis…",
            ),
        };
        if enabled {
            start::paragraph(ui, [right + 4, top + 74, grab[2] - 8, 44], note, 0);
        }
        if let Some(combo) = self.editor.combo {
            let rect = match combo {
                Command => command_rect,
                Key => key_rect,
                Device => device_rect,
                Component => component_rect,
                Element => element_rect,
                Direction => direction_rect,
            };
            let component = component.to_owned();
            self.controls_dropdown(ui, w, rect, combo, &component);
        }
    }
    fn controls_dropdown(
        &mut self,
        ui: &mut Ui,
        w: i32,
        [x, y, width, _]: Rect,
        combo: Combo,
        component: &str,
    ) {
        let ed = &self.editor;
        let l = &self.lang;
        let height = ed.choices.len().min(POP_ROWS) as i32 * 19;
        let y = y - height - 2;
        let width = width.max(145);
        self.widgets
            .hit([160, 0, w - 160, y + height + 320], Hit::Edit(Cancel));
        sunken(ui, [x, y, width, height + 2]);
        let scroll = ed.choices.len() > POP_ROWS;
        let content = width - if scroll { 19 } else { 4 };
        for (i, name) in ed.choices.iter().enumerate().skip(ed.first).take(POP_ROWS) {
            let r = [x + 2, y + 1 + (i - ed.first) as i32 * 19, content, 19];
            let title = match combo {
                Combo::Command => format!("{name} - {}", description(l, name)),
                Combo::Key => key_label(l, name),
                Combo::Device => pad_name(i),
                Combo::Component => component_label(l, name, 0)
                    .trim_end_matches('1')
                    .trim()
                    .to_owned(),
                Combo::Direction => direction_label(l, component, name.parse().unwrap_or_default()),
                Combo::Element => (i + 1).to_string(),
            };
            let color = if i == ed.focus {
                ui.rect(r, SELECT);
                WHITE
            } else {
                if contains(r, self.widgets.pointer) {
                    ui.rect(r, 0xe4f0fe);
                }
                INK
            };
            label(ui, [r[0] + 3, r[1], r[2] - 4, r[3]], &title, false, color);
            self.widgets.hit(r, Hit::Edit(Pick(i)));
        }
        if scroll {
            let x = x + width - 17;
            for (dy, n, s) in [(1, -1, "▲"), (height - 16, 1, "▼")] {
                self.widgets
                    .button(ui, [x, y + dy, 16, 17], Hit::Edit(Scroll(n)), s, true);
            }
            let track = height - 33;
            let thumb = (track * POP_ROWS as i32 / ed.choices.len() as i32).max(14);
            let py =
                y + 18 + ed.first as i32 * (track - thumb) / (ed.choices.len() - POP_ROWS) as i32;
            ui.rect([x, y + 18, 16, track], FACE);
            ui.rect([x, py, 16, thumb], EDGE);
            self.widgets.hit(
                [x, y + 18, 16, py - y - 18],
                Hit::Edit(Scroll(-(POP_ROWS as i32))),
            );
            self.widgets.hit(
                [x, py + thumb, 16, y + 18 + track - py - thumb],
                Hit::Edit(Scroll(POP_ROWS as i32)),
            );
        }
    }

    pub(in super::super) fn controls_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let x = 168;
        let width = w - x - 8;
        // Designer base panel is 699x661. The list stretches, the two
        // group boxes keep their height and anchor to the bottom.
        let bottom = h - 378;
        let selected = self.editor.selected;
        let slot = selected
            .and_then(|i| self.controls.bindings.get(i))
            .and_then(|b| match &b.input {
                ControlInput::Joystick { device, .. } => device_index(device),
                _ => None,
            })
            .unwrap_or_default();
        let pad = gamepads().get(slot).copied().flatten();
        if let Some((buttons, axes)) = pad
            && let Some(b) = selected.and_then(|i| self.controls.bindings.get_mut(i))
        {
            self.editor.capture_pad(b, buttons, axes);
        }
        self.controls_list(ui, w, bottom);
        let l = &self.lang;
        let count = self.controls.bindings.len();
        for (dx, dy, action, id, name, on) in [
            (0, 9, Add, "add", "Add", true),
            (104, 9, Remove, "remove", "Remove", selected.is_some()),
            (208, 9, Import, "import", "Import…", true),
            (312, 9, Export, "export", "Export…", true),
            (
                width - 200,
                9,
                Move(-1),
                "up",
                "Up",
                selected.is_some_and(|i| i > 0),
            ),
            (
                width - 96,
                9,
                Move(1),
                "down",
                "Down",
                selected.is_some_and(|i| i + 1 < count),
            ),
            (0, 40, Reset, "reset", "Reset to defaults", true),
        ] {
            self.widgets.button(
                ui,
                [x + dx, bottom + dy, 96, 26],
                Hit::Edit(action),
                t(l, id, name),
                on,
            );
        }
        group(
            ui,
            [x, h - 176, width, 168],
            t(l, "attached", "Attached joysticks"),
            SECTIONS[2].3,
        );
        if let Some((buttons, axes)) = pad {
            indicators(ui, [x + 8, h - 160, width - 16, 144], slot, buttons, axes);
        }
        self.binding_panel(ui, w, bottom + 66);
        let ed = &self.editor;
        if ed.files.is_empty() && !ed.reset {
            return;
        }
        let l = &self.lang;
        let y = bottom + 36;
        let height = if ed.reset { 98 } else { 220 };
        self.widgets.hit([160, 0, w - 160, h], Hit::Edit(Cancel));
        ui.rect([x, y, width, height], FACE);
        ui.border([x, y, width, height], EDGE);
        if ed.reset {
            label(
                ui,
                [x + 12, y + 9, width - 24, 32],
                t(l, "reset_question", "Reset controls to defaults?"),
                false,
                INK,
            );
            self.widgets.button(
                ui,
                [w - 210, y + height - 36, 92, 26],
                Hit::Edit(ConfirmReset),
                t(l, "reset", "Reset"),
                true,
            );
        } else {
            bar(
                ui,
                [x + 5, y + 5, width - 10, 22],
                t(l, "import", "Import…"),
            );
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
        }
        self.widgets.button(
            ui,
            [w - 112, y + height - 36, 92, 26],
            Hit::Edit(Cancel),
            tr(l, "menu.cancel", "Cancel"),
            true,
        );
    }
}
fn device_index(raw: &str) -> Option<usize> {
    if raw.eq_ignore_ascii_case("xinput") {
        Some(0)
    } else {
        raw.parse().ok()
    }
}
fn pad_name(index: usize) -> String {
    format!(
        "{} {}",
        if cfg!(windows) { "XInput" } else { "SDL2" },
        index.saturating_add(1)
    )
}
fn indicators(ui: &mut Ui, [x, y, width, _]: Rect, slot: usize, buttons: u16, axes: [f32; 6]) {
    let active = 0x5ca949;
    ui.image(&menu("icon_gamepad"), [x + 8, y + 14, 24, 24]);
    label(ui, [x + 37, y + 14, 80, 24], &pad_name(slot), true, INK);
    let span = (width - 120) / 6;
    for (i, (name, value)) in ["LX", "LY", "RX", "RY", "LT", "RT"]
        .into_iter()
        .zip(axes)
        .enumerate()
    {
        let x = x + 114 + i as i32 * span;
        label(
            ui,
            [x, y + 8, span - 6, 21],
            &format!("{name}  {value:.2}"),
            false,
            INK,
        );
        let bg = [x, y + 32, span - 8, 16];
        ui.rect(bg, WHITE);
        let neutral = if i >= 4 { 0 } else { (span - 8) / 2 };
        let px = (value * (span - 8 - neutral) as f32) as i32;
        if px != 0 {
            ui.rect([x + neutral + px.min(0), y + 32, px.abs(), 16], active);
        }
        ui.rect([x + neutral, y + 32, 1, 16], INK);
        ui.border(bg, EDGE);
    }
    for (i, mask) in PAD_BUTTONS.iter().enumerate() {
        let r = [x + 114 + i as i32 * 40, y + 58, 36, 23];
        ui.rect(r, if buttons & mask != 0 { active } else { WHITE });
        ui.border(r, EDGE);
        label(
            ui,
            [r[0] + 7, r[1], 28, 23],
            &format!("B{}", i + 1),
            false,
            INK,
        );
    }
    for (dx, dy, mask) in [(0, -1, 1), (0, 1, 2), (-1, 0, 4), (1, 0, 8)] {
        let r = [x + 55 + dx * 16, y + 70 + dy * 16, 15, 15];
        ui.rect(r, if buttons & mask != 0 { active } else { WHITE });
        ui.border(r, EDGE);
    }
    label(ui, [x + 55, y + 70, 16, 15], "H1", false, INK);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hk_assignment_aliases_do_not_change_serialized_controls() -> Result<()> {
        let l = Language::read(&asset().join("Languages/zh-HK.xlf"))?;
        let controls = Controls::read(&asset().join("Controls/Default.controls"))?;
        for (id, title) in [
            ("list_command", "控制"),
            ("list_type", "模式"),
            ("list_description", "說明"),
            ("list_assignment", "賦值"),
            ("list_type_digital", "數位"),
            ("selection_joystick_assignment", "指定位置："),
            ("selection_command_option", "Command Option:"),
            ("attached", "已找到操縱桿"),
        ] {
            assert_eq!(t(&l, id, ""), title);
        }
        let labels: Vec<_> = controls
            .bindings
            .iter()
            .map(|b| assignment(&l, &b.input))
            .collect();
        for label in [
            "鍵盤, Z",
            "鍵盤, Comma (,)",
            "鍵盤, Right bracket (])",
            "鍵盤, Shift + Enter",
        ] {
            assert!(labels.iter().any(|s| s == label), "{label}");
        }
        assert_eq!(
            description(&l, "LOCOBRAKE_DECREASE"),
            "把機動列車的制動減少一級"
        );
        assert_eq!(
            description(&l, "LOCOBRAKE_INCREASE"),
            "把機動列車的制動增加一級"
        );
        assert!(half("CAMERA_MOVE_UP"));
        assert!(full("REVERSER_FULLAXIS"));
        assert_eq!(controls, Controls::parse(&controls.export())?);
        Ok(())
    }
    #[test]
    fn live_joystick_button_hat_and_axis_keep_option() -> Result<()> {
        let mut editor = Editor::default();
        let mut bindings = Controls::parse("BRAKE_HALFAXIS, joystick, 0, axis, 1, 1, 4")?;
        let b = &mut bindings.bindings[0];
        editor.grab = true;
        editor.capture_pad(b, 0, [0.; 6]);
        assert!(editor.grab);
        editor.capture_pad(b, 0, [0., -0.9, 0., 0., 0., 0.]);
        assert_eq!(b.input, joystick("axis", 1, -1));
        b.command = "SECURITY_A1".into();
        editor.grab = true;
        editor.capture_pad(b, PAD_BUTTONS[3], [0.; 6]);
        assert_eq!(b.input, joystick("button", 3, 0));
        editor.grab = true;
        editor.capture_pad(b, PAD_HAT[5], [0.; 6]);
        assert_eq!(b.input, joystick("hat", 0, 5));
        editor.open(Combo::Device, b);
        editor.pick(2, b)?;
        editor.grab = true;
        editor.capture_pad(b, PAD_BUTTONS[1], [0.; 6]);
        assert!(matches!(&b.input, ControlInput::Joystick{device,element:1,..} if device=="2"));
        assert_eq!(b.option, 4);
        assert_eq!(bindings, Controls::parse(&bindings.export())?);
        Ok(())
    }
    #[test]
    fn editor_live_selection_dropdown_modifier_reorder_and_reset() -> Result<()> {
        let mut f = Form::new(
            Options::default(),
            Controls::parse("SECURITY_A1, keyboard, Y, 5, 8")?,
        )?;
        f.customize();
        f.edit(Add, false)?;
        f.edit(Open(Combo::Command), false)?;
        let row = f
            .editor
            .choices
            .iter()
            .position(|s| s == "POWER_ANY_NOTCH")
            .context("command")?;
        f.edit(Pick(row), false)?;
        f.edit(OptionStep(1), false)?;
        f.edit(Open(Combo::Key), false)?;
        let row = f
            .editor
            .choices
            .iter()
            .position(|s| s == "RBracket")
            .context("key")?;
        f.edit(Pick(row), false)?;
        f.edit(Modifier(2), false)?;
        f.edit(Move(-1), false)?;
        assert_eq!(
            f.controls,
            Controls::parse(
                "POWER_ANY_NOTCH, keyboard, RBracket, 2, 1\nSECURITY_A1, keyboard, Y, 5, 8"
            )?
        );
        f.edit(Keyboard(false), false)?;
        f.edit(Open(Combo::Component), false)?;
        f.edit(Pick(1), false)?;
        f.edit(Open(Combo::Direction), false)?;
        f.edit(Pick(0), false)?;
        assert_eq!(f.controls.bindings[0].input, joystick("axis", 0, -1));
        f.edit(Reset, false)?;
        f.key(KeyCode::Escape, "", 0);
        assert_eq!(f.controls.bindings.len(), 2);
        f.edit(Reset, false)?;
        f.edit(ConfirmReset, false)?;
        let mut expected = Controls::read(&asset().join("Controls/Default.controls"))?;
        crate::ui::ensure_modern_control_defaults(&mut expected);
        assert_eq!(f.controls, expected);
        Ok(())
    }
    #[test]
    fn about_interrupts_grab_without_blocking_launcher() -> Result<()> {
        let controls = Controls::read(&asset().join("Controls/Default.controls"))?;
        let mut f = Form::new(Options::default(), controls.clone())?;
        f.customize();
        f.key(KeyCode::Home, "", 0);
        assert_eq!(f.editor.selected, Some(0));
        let mut ui = Ui::new()?;
        ui.begin([859, 661]);
        f.draw(&mut ui, 859, 661)?;
        f.edit(Grab, false)?;
        f.click(10, 661 - 142 + 76, false);
        assert!(f.about && f.about_focus && !f.editor.grab);
        // About opens as an independent OS window so main launcher controls stay responsive.
        f.key(KeyCode::End, "", 0);
        assert_eq!(f.editor.selected, Some(f.controls.bindings.len() - 1));
        assert_eq!(f.controls, controls);
        Ok(())
    }
    #[test]
    fn classic_form_thumb_drag_and_capture_hit_targets() -> Result<()> {
        let mut f = Form::new(
            Options::default(),
            Controls::read(&asset().join("Controls/Default.controls"))?,
        )?;
        f.customize();
        let mut ui = Ui::new()?;
        let redraw = |f: &mut Form, ui: &mut Ui| {
            ui.begin([859, 661]);
            f.draw(ui, 859, 661)
        };
        redraw(&mut f, &mut ui)?;
        let [x, y, w, h] = f
            .widgets
            .hits
            .iter()
            .find_map(|(r, h)| matches!(h, Hit::Edit(Drag(..))).then_some(*r))
            .context("scroll thumb")?;
        f.click(x + w / 2, y + h / 2, false);
        f.move_to(x, 660);
        f.release();
        assert_eq!(f.editor.offset + f.editor.rows, f.controls.bindings.len());
        f.move_to(x, 0);
        assert!(f.editor.offset > 0);
        redraw(&mut f, &mut ui)?;
        f.click(203, 70, false);
        redraw(&mut f, &mut ui)?;
        assert_eq!(f.editor.selected, Some(f.editor.offset));
        assert!(f.widgets.hits.iter().any(|(_, id)| *id == Hit::Edit(Grab)));
        assert!(
            !f.widgets
                .hits
                .iter()
                .any(|(_, id)| *id == Hit::Edit(Open(Combo::Component)))
        );
        f.click(300, 376, false);
        redraw(&mut f, &mut ui)?;
        assert!(
            f.widgets
                .hits
                .iter()
                .any(|(_, id)| matches!(id, Hit::Edit(Pick(_))))
        );
        Ok(())
    }
}
