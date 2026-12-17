//! OpenBVE/System/Input/Controls.cs:19–44,112–353. Preserve assignment
//! order and repeated command names (e.g. Enter and KeypadEnter).
use super::*;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub bindings: Vec<Binding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub command: String,
    pub input: ControlInput,
    pub option: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlInput {
    Keyboard {
        key: String,
        modifiers: i32,
    },
    /// Keep legacy numeric device IDs and GUIDs for resolution by the input host.
    Joystick {
        device: String,
        component: String,
        element: i32,
        direction: i32,
    },
    /// Retain assignments for other hosts (e.g. RailDriver) on export.
    Other(String),
}

impl Controls {
    pub fn read(path: &Path) -> Result<Self> {
        // The obsolete SDL-controls recovery path uses this older filename.
        let fallback = path.with_file_name("Default.controls");
        if !path.exists()
            && path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Default keyboard assignment.controls"))
            && fallback.is_file()
        {
            return Self::parse(&read(&fallback)?);
        }
        Self::parse(&read(path)?)
    }
    pub fn parse(text: &str) -> Result<Self> {
        let mut bindings = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = content(line);
            if line.is_empty() {
                continue;
            }
            let malformed = || invalid(format!("control line {}: {line}", i + 1));
            let fields: Vec<_> = line.split(',').map(str::trim).collect();
            let command = fields[0].to_ascii_uppercase();
            let method = fields.get(1).ok_or_else(malformed)?.to_ascii_lowercase();
            let field = |n: usize| {
                fields
                    .get(n)
                    .copied()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(malformed)
            };
            let number = |n| field(n)?.parse::<i32>().map_err(|_| malformed());
            let (input, option) = match method.as_str() {
                "keyboard" => {
                    let key = field(2)?;
                    if key.parse::<i32>().is_ok() {
                        return Err(FormatError::Unsupported("legacy SDL key numbers".into()));
                    }
                    (
                        ControlInput::Keyboard {
                            key: key.to_owned(),
                            modifiers: number(3)?,
                        },
                        4,
                    )
                }
                "joystick" => {
                    let component = field(3)?.to_ascii_lowercase();
                    let (direction, option) = match component.as_str() {
                        "button" => (0, 5),
                        "axis" | "hat" => (number(5)?, 6),
                        _ => return Err(malformed()),
                    };
                    (
                        ControlInput::Joystick {
                            device: field(2)?.to_owned(),
                            component,
                            element: number(4)?,
                            direction,
                        },
                        option,
                    )
                }
                _ => (ControlInput::Other(fields[1..].join(", ")), fields.len()),
            };
            bindings.push(Binding {
                command,
                input,
                option: number(option).unwrap_or_default(),
            });
        }
        Ok(Self { bindings })
    }
    pub fn export(&self) -> String {
        let mut text = String::from("\u{feff}; Current control configuration\r\n");
        for binding in &self.bindings {
            let option = binding.option;
            let input = match &binding.input {
                ControlInput::Keyboard { key, modifiers } => {
                    format!("keyboard, {key}, {modifiers}, {option}")
                }
                ControlInput::Joystick {
                    device,
                    component,
                    element,
                    direction,
                } => {
                    let mut term = format!("joystick, {device}, {component}, {element}");
                    if !component.eq_ignore_ascii_case("button") {
                        term.push_str(&format!(", {direction}"));
                    }
                    format!("{term}, {option}")
                }
                ControlInput::Other(other) => other.clone(),
            };
            text.push_str(&format!("{}, {input}\r\n", binding.command));
        }
        text
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let exported = self.export();
        if Self::parse(&exported)? != *self {
            return Err(invalid("control data cannot round-trip"));
        }
        fs::write(path, exported).map_err(|e| FormatError::io(path, e))
    }
}
