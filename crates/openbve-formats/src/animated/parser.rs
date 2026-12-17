//! CFG token handling follows `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/CFG/ConfigFile.cs`
//! and `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/Block.cs`.
//! Numeric prefixes and vector lengths follow `reference/OpenBVE-master/source/OpenBveApi/Math/Math.cs`
//! and `reference/OpenBVE-master/source/OpenBveApi/System/Text.cs`.
//! Section semantics follow `reference/OpenBVE-master/source/Plugins/Object.Animated/Plugin.Parser.cs`.

use super::*;
use crate::numeric::number;
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, FormatError>;

#[derive(Debug, Clone, Copy)]
struct Field<'a> {
    line: usize,
    column: usize,
    value: &'a str,
}

struct Block<'a> {
    path: &'a Path,
    line: usize,
    section: String,
    fields: BTreeMap<String, Field<'a>>,
    raw: Vec<Field<'a>>,
    warnings: Vec<DiagnosticWarning>,
    external: Vec<(String, String)>,
}

fn normalized(name: &str) -> String {
    // ConfigFile removes spaces, then EnumCache retries without underscores.
    name.trim().replace([' ', '_'], "").to_ascii_lowercase()
}

fn paths(value: &str) -> Vec<Option<String>> {
    value
        .split(',')
        .map(|s| {
            let path = s.trim();
            if path.is_empty() || path.eq_ignore_ascii_case("null") {
                None
            } else {
                Some(path.to_owned())
            }
        })
        .collect()
}

impl<'a> Block<'a> {
    fn warn(&mut self, f: Field<'_>, message: impl Into<String>) {
        self.warnings.push(DiagnosticWarning {
            path: self.path.into(),
            line: f.line,
            column: f.column,
            message: message.into(),
        });
    }

    fn push(&mut self, line: usize, raw: &'a str, text: &'a str) {
        let field = |value: &'a str| {
            let start = raw.len() - raw.trim_start().len() + text.len() - value.len();
            Field {
                line,
                column: raw[..start].chars().count() + 1,
                value,
            }
        };
        if let Some((key, value)) = text.split_once('=') {
            let value = field(value.trim_start());
            let name = normalized(key);
            if let std::collections::btree_map::Entry::Vacant(entry) = self.fields.entry(name) {
                entry.insert(value);
            } else {
                self.warn(value, format!("duplicate key {key}, using first value"));
            }
        } else {
            self.raw.push(field(text));
        }
    }

    fn vector<const N: usize>(&mut self, name: &str, default: [f64; N]) -> [f64; N] {
        let Some(field) = self.fields.remove(name) else {
            return default;
        };
        let mut parts = field.value.split(',');
        let mut out = default;
        for x in &mut out {
            match parts.next().and_then(number) {
                Some(n) => *x = n,
                None => self.warn(field, format!("invalid {name} component")),
            }
        }
        if parts.next().is_some() {
            self.warn(field, format!("extra {name} component"));
        }
        out
    }

    fn nonnegative(&mut self, name: &str, default: f64) -> f64 {
        let Some(f) = self.fields.remove(name) else {
            return default;
        };
        if let Some(n) = number(f.value).filter(|x| *x >= 0.) {
            return n;
        }
        self.warn(f, format!("expected non-negative {name}"));
        default
    }

    fn boolean(&mut self, name: &str) -> Option<bool> {
        let f = self.fields.remove(name)?;
        match f.value.to_ascii_lowercase().as_str() {
            "1" | "true" => Some(true),
            "0" | "false" => Some(false),
            _ => {
                self.warn(f, format!("invalid boolean {name}"));
                None
            }
        }
    }

    fn compile(&self, field: Field<'_>, rpn: bool) -> Result<FunctionScriptProgram> {
        let p = if rpn {
            FunctionScriptProgram::rpn(field.value)
        } else {
            FunctionScriptProgram::infix(field.value)
        };
        p.map_err(|e| FormatError::parse(self.path, field.line, field.column, e.to_string()))
    }

    fn function(
        &mut self,
        name: &str,
        rpn: bool,
        external: bool,
    ) -> Result<Option<FunctionScriptProgram>> {
        if let Some(field) = self.fields.remove(&format!("{name}function")) {
            return self.compile(field, false).map(Some);
        }
        if rpn && let Some(field) = self.fields.remove(&format!("{name}functionrpn")) {
            return self.compile(field, true).map(Some);
        }
        if external && let Some(f) = self.fields.remove(&format!("{name}script")) {
            self.warn(
                f,
                format!("external {name} script requires a separate host"),
            );
            self.external.push((name.to_owned(), f.value.into()));
        }
        Ok(None)
    }

    fn damping(&mut self, name: &str) -> Result<Option<Damping>> {
        let Some(f) = self.fields.remove(name) else {
            return Ok(None);
        };
        let bad = || {
            FormatError::parse(
                self.path,
                f.line,
                f.column,
                "damping needs two positive numbers",
            )
        };
        let pair = f.value.split_once(',').ok_or_else(bad)?;
        let read = |s: &str| {
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.)
                .ok_or_else(bad)
        };
        Damping::new(read(pair.0)?, read(pair.1)?).map(Some)
    }

    fn object(&mut self, position: DVec3) -> Result<ObjectBlock> {
        let states = if let Some(f) = self.fields.remove("states") {
            paths(f.value)
        } else {
            self.warn(
                Field {
                    line: self.line,
                    column: 1,
                    value: "",
                },
                "missing States",
            );
            Vec::new()
        };
        let mut object = ObjectBlock::new(position, states);
        object.state_function = self.function("state", true, true)?;
        for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
            let t = format!("translate{axis}");
            let r = format!("rotate{axis}");
            let def = object.translation_axes[i].to_array();
            object.translation_axes[i] =
                DVec3::from_array(self.vector(&format!("{t}direction"), def));
            object.rotation_axes[i] = DVec3::from_array(self.vector(&format!("{r}direction"), def));
            object.translation[i] = self.function(&t, true, true)?;
            object.rotation[i] = self.function(&r, true, true)?;
            object.translation_damping[i] = self.damping(&format!("{t}damping"))?;
            object.damping[i] = self.damping(&format!("{r}damping"))?;
            object.scale[i] = self.function(&format!("scale{axis}"), false, true)?;
            if i < 2 {
                let uv = format!("textureshift{axis}");
                object.texture_axes[i] = DVec2::from_array(
                    self.vector(&format!("{uv}direction"), object.texture_axes[i].to_array()),
                );
                object.texture_shift[i] = self.function(&uv, true, true)?;
            }
        }
        object.track_follower = self.function("trackfollower", false, true)?;
        let axle_field = self.fields.get("axles").copied();
        object.axles = DVec2::from_array(self.vector("axles", object.axles.to_array()));
        if object.axles.x <= object.axles.y
            && let Some(f) = axle_field
        {
            self.warn(f, "rear axle must be behind front axle");
            object.axles = DVec2::new(0.5, -0.5);
        }
        if let Some(f) = self.fields.remove("textureoverride") {
            match f.value.to_ascii_lowercase().as_str() {
                "none" => {}
                "timetable" => {
                    object.texture_override = TextureOverride::Timetable;
                    object.state_function = Some(FunctionScriptProgram::infix("timetable")?);
                }
                _ => self.warn(f, "unknown texture override"),
            }
        }
        object.refresh_rate = self.nonnegative("refreshrate", 0.);
        object.external_scripts = std::mem::take(&mut self.external);
        Ok(object)
    }

    fn sound(
        &mut self,
        position: DVec3,
        change: bool,
        object_section: Option<usize>,
    ) -> Result<SoundBlock> {
        let single_buffer = self.fields.contains_key("filename");
        let files = if let Some(f) = self.fields.remove("filename") {
            vec![Some(f.value.to_owned())]
        } else if change && let Some(f) = self.fields.remove("filenames") {
            paths(f.value)
        } else {
            return Err(FormatError::parse(
                self.path,
                self.line,
                1,
                "missing sound file",
            ));
        };
        let mut sound = SoundBlock {
            position,
            files,
            single_buffer,
            object_section,
            radius: self.nonnegative("radius", 30.),
            volume: self.nonnegative("volume", 1.),
            pitch: 1.,
            pitch_function: None,
            volume_function: None,
            track_follower: None,
            play_on_show: None,
            play_on_hide: None,
        };
        if change {
            sound.pitch = self.nonnegative("pitch", 1.);
            sound.play_on_show = self.boolean("playonshow");
            sound.play_on_hide = self.boolean("playonhide");
        } else {
            // The sound plugin consumes Pitch as a function before PitchFunction.
            sound.pitch_function = if let Some(f) = self.fields.remove("pitch") {
                Some(self.compile(f, false)?)
            } else {
                self.function("pitch", false, false)?
            };
            sound.volume_function = self.function("volume", false, false)?;
            sound.track_follower = self.function("trackfollower", false, false)?;
        }
        Ok(sound)
    }

    fn finish(mut self, doc: &mut AnimatedDocument, objects: &mut Vec<usize>) -> Result<()> {
        let position = DVec3::from_array(self.vector("position", [0.; 3]));
        let index = doc.sections.len();
        match self.section.as_str() {
            "include" => {
                let files = self
                    .raw
                    .drain(..)
                    .map(|f| f.value.to_owned())
                    .collect::<Vec<_>>();
                objects.extend(std::iter::repeat_n(index, files.len()));
                doc.sections
                    .push(AnimatedSection::Include(IncludeBlock { position, files }));
            }
            "object" => {
                objects.push(index);
                doc.sections
                    .push(AnimatedSection::Object(Box::new(self.object(position)?)));
            }
            "sound" => doc.sections.push(AnimatedSection::Sound(Box::new(
                self.sound(position, false, None)?,
            ))),
            "statechangesound" => {
                // An include can expand to several objects. Its exact count
                // is only known when loading the referenced files.
                let object = objects.pop().or_else(|| doc.sections.iter().rposition(|section|
                    matches!(section, AnimatedSection::Include(include) if !include.files.is_empty())
                )).ok_or_else(|| {
                    FormatError::parse(self.path, self.line, 1, "no preceding object")
                })?;
                doc.sections
                    .push(AnimatedSection::StateChangeSound(Box::new(self.sound(
                        position,
                        true,
                        Some(object),
                    )?)));
            }
            _ => self.warn(
                Field {
                    line: self.line,
                    column: 1,
                    value: "",
                },
                format!("unknown section {}", self.section),
            ),
        }
        if doc.sections.len() > index {
            doc.section_lines.push(self.line);
        }
        for (key, f) in std::mem::take(&mut self.fields) {
            self.warn(f, format!("unknown or shadowed key {key}={}", f.value));
        }
        for f in std::mem::take(&mut self.raw) {
            self.warn(f, format!("unexpected data {}", f.value));
        }
        doc.warnings.extend(self.warnings);
        Ok(())
    }
}

/// Parse all four animated section kinds while preserving source locations.
/// Unknown fields produce diagnostics. Invalid formulas return a source error.
pub fn parse_animated(source: &str, path: &Path) -> Result<AnimatedDocument> {
    let mut doc = AnimatedDocument {
        path: path.into(),
        sections: Vec::new(),
        section_lines: Vec::new(),
        warnings: Vec::new(),
    };
    let mut block: Option<Block<'_>> = None;
    let mut objects = Vec::new();
    let lines = source
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    for (idx, raw) in lines.split('\n').enumerate() {
        let line = idx + 1;
        let text = raw.split_once(';').map_or(raw, |(v, _)| v).trim();
        if text.is_empty() {
            continue;
        }
        if let Some(header) = text.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some(old) = block.take() {
                old.finish(&mut doc, &mut objects)?;
            }
            let section = normalized(header)
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .to_owned();
            block = Some(Block {
                path,
                line,
                section,
                fields: BTreeMap::new(),
                raw: Vec::new(),
                warnings: Vec::new(),
                external: Vec::new(),
            });
        } else if let Some(b) = &mut block {
            b.push(line, raw, text);
        } else {
            doc.warnings.push(DiagnosticWarning {
                path: path.into(),
                line,
                column: 1,
                message: format!("data outside section {text}"),
            });
        }
    }
    if let Some(last) = block {
        last.finish(&mut doc, &mut objects)?;
    }
    doc.warnings.sort_by_key(|w| w.line);
    Ok(doc)
}
