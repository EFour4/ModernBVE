use super::*;
use winit::keyboard::KeyCode;

#[derive(Default)]
pub struct Console {
    pub open: bool,
    pub disabled: bool,
    input: String,
    filter: usize,
    scroll: usize,
}
impl Console {
    pub fn filter(&mut self, filter: &str) -> Result<()> {
        self.filter = CHANNELS
            .iter()
            .position(|s| *s == filter)
            .context("unknown channel")?;
        self.scroll = 0;
        Ok(())
    }
    pub fn scroll(&mut self, lines: i32) {
        self.scroll = self.scroll.saturating_add_signed(lines as isize).min(2047);
    }
    pub fn key(&mut self, key: KeyCode, text: Option<&str>) -> Option<String> {
        match key {
            KeyCode::Escape => self.open = false,
            KeyCode::PageUp => self.scroll(10),
            KeyCode::PageDown => self.scroll(-10),
            KeyCode::End => self.scroll = 0,
            KeyCode::Tab => {
                self.filter = (self.filter + 1) % CHANNELS.len();
                self.scroll = 0;
            }
            KeyCode::Backspace => {
                self.input.pop();
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                self.scroll = 0;
                return Some(std::mem::take(&mut self.input));
            }
            _ => {
                if let Some(s) = text
                    && self.input.len() < 1024
                {
                    self.input.extend(s.chars().filter(|c| !c.is_control()));
                }
            }
        }
        None
    }
    pub fn draw(&self, ui: &mut crate::ui::Ui, [w, h]: [i32; 2]) {
        if !self.open {
            return;
        }
        let rows = (h / 32).clamp(2, 32);
        let bottom = rows * 18 + 48;
        ui.rect([0, 0, w, bottom], 0x101820);
        ui.text(
            10,
            3,
            &format!(
                "ModernBVE   [{}]   Tab filter   PgUp / PgDn   F12 close",
                CHANNELS[self.filter]
            ),
            14,
            true,
            0x83e4ed,
        );
        if let Ok(lines) = tail(CHANNELS[self.filter], self.scroll, rows as usize) {
            let mut visible = VecDeque::new();
            for line in lines.iter().rev() {
                let utc = line["utc"]
                    .as_str()
                    .and_then(|t| t.get(11..23))
                    .unwrap_or_default();
                let channel = line["channel"].as_str().unwrap_or_default();
                let msg = line["message"].as_str().unwrap_or_default();
                let color = match line["level"].as_str() {
                    Some("warn") => 0xffcf72,
                    Some("error") => 0xff8888,
                    _ => 0xe2ecf0,
                };
                let label = format!("{utc}  {channel}  {msg}");
                let chars = label.chars().take(4096).collect::<Vec<_>>();
                for part in chars.chunks(((w - 20) / 9).max(1) as usize).rev() {
                    visible.push_front((part.iter().collect::<String>(), color));
                    if visible.len() >= rows as usize {
                        break;
                    }
                }
                if visible.len() >= rows as usize {
                    break;
                }
            }
            for (i, (label, color)) in visible.iter().enumerate() {
                ui.text(10, 23 + i as i32 * 18, label, 14, false, *color);
            }
        }
        ui.text(
            10,
            bottom - 22,
            &format!("> {}_", self.input),
            15,
            true,
            0xaaffaa,
        );
    }
}
#[test]
fn edit_and_filter() {
    let mut c = Console::default();
    c.key(KeyCode::KeyJ, Some("jump 屯門x"));
    c.key(KeyCode::Backspace, None);
    assert_eq!(c.key(KeyCode::Enter, None).as_deref(), Some("jump 屯門"));
    assert!(c.filter("rhi").is_ok());
    assert!(c.filter("missing").is_err());
}
