//! OpenBVE/System/Options.cs:273–389,437ff. Keep raw lines (including
//! comments, duplicate sections, recent path lists, BOM and line endings).
use super::*;
use crate::encoding::TextEncoding;
use std::ops::Range;

#[derive(Default, Debug, Clone)]
pub struct Options {
    text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphicsOptions {
    pub backend: String,
    pub adapter: String,
    pub ray_tracing: String,
    /// Zero requests automatic sizing.
    pub vram_mib: u32,
}

impl Default for GraphicsOptions {
    fn default() -> Self {
        Self {
            backend: "Vulkan 1.3".into(),
            adapter: "Auto".into(),
            ray_tracing: "Auto".into(),
            vram_mib: 0,
        }
    }
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

impl Options {
    // Options.cs:384–395 stores repeated code pages, keyed by the path on
    // the right. A normal key-value lookup loses paths sharing an encoding.
    pub fn encoding_for(&self, train: bool, path: &Path) -> Option<TextEncoding> {
        let section = if train {
            "trainEncodings"
        } else {
            "routeEncodings"
        };
        let wanted = path.to_str()?;
        self.recent(section).into_iter().find_map(|entry| {
            let (code, name) = entry.to_str()?.split_once('=')?;
            if name.trim().eq_ignore_ascii_case(wanted) {
                TextEncoding::from_label(code)
            } else {
                None
            }
        })
    }
    pub fn set_encoding(
        &mut self,
        train: bool,
        path: &Path,
        encoding: Option<TextEncoding>,
    ) -> Result<()> {
        let name = path
            .to_str()
            .filter(|n| !n.contains(['\r', '\n', ';']))
            .ok_or_else(|| invalid("invalid encoding path"))?;
        let section = if train {
            "trainEncodings"
        } else {
            "routeEncodings"
        };
        let page = encoding.map(|enc| {
            match enc {
                TextEncoding::Utf8 => 65001,
                TextEncoding::Utf16Le => 1200,
                TextEncoding::Utf16Be => 1201,
                TextEncoding::ShiftJis => 932,
                TextEncoding::Big5 => 950,
                TextEncoding::Gb18030 => 54936,
                TextEncoding::EucKr => 949,
                TextEncoding::Windows1252 => 1252,
            }
            .to_string()
        });

        self.set_path_value(section, name, page.as_deref())
    }
    /// Keep repeated pack names just like the repeated code pages above.
    pub fn signals_for(&self, path: &Path) -> Option<&str> {
        let mut active = false;
        let wanted = path.to_str()?;
        for raw in self.text.lines() {
            let line = content(raw);
            if let Some(header) = line.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
                active = header.eq_ignore_ascii_case("routeSignals");
            } else if active
                && let Some((pack, key)) = line.split_once('=')
                && key.trim().eq_ignore_ascii_case(wanted)
            {
                return Some(pack.trim());
            }
        }
        None
    }
    pub fn set_signals(&mut self, path: &Path, pack: &str) -> Result<()> {
        let name = path
            .to_str()
            .filter(|n| !n.contains(['\r', '\n', ';']))
            .ok_or_else(|| invalid("invalid route path"))?;
        if pack.contains(['=', '\r', '\n', ';', '[', ']']) {
            return Err(invalid("invalid signal pack"));
        }
        self.set_path_value("routeSignals", name, (!pack.is_empty()).then_some(pack))
    }
    fn set_path_value(&mut self, section: &str, name: &str, value: Option<&str>) -> Result<()> {
        let mut active = false;
        let mut next = String::new();
        let mut insertion = None;
        for raw in self.text.split_inclusive('\n') {
            let line = content(raw);
            if let Some(heading) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = heading.eq_ignore_ascii_case(section);
            } else if active
                && line
                    .split_once('=')
                    .is_some_and(|(_, p)| p.trim().eq_ignore_ascii_case(name))
            {
                continue;
            }
            next.push_str(raw);
            if active {
                insertion = Some(next.len());
            }
        }
        if let Some(page) = value {
            let eol = if next.contains('\n') && !next.contains("\r\n") {
                "\n"
            } else {
                "\r\n"
            };
            let at = insertion.unwrap_or(next.len());
            let mut entry = String::new();
            if at > 0 && !next[..at].ends_with(['\n', '\u{feff}']) {
                entry.push_str(eol);
            }
            if insertion.is_none() {
                entry.push_str(&format!("[{section}]{eol}"));
            }
            entry.push_str(&format!("{page} = {name}{eol}"));
            next.insert_str(at, &entry);
        }
        self.text = next;
        Ok(())
    }
    pub fn read(path: &Path) -> Result<Self> {
        Ok(Self { text: read(path)? })
    }
    pub fn parse(text: &str) -> Self {
        Self {
            text: text.to_owned(),
        }
    }
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        fs::write(path, &self.text).map_err(|e| FormatError::io(path, e))
    }

    /// Last effective value range, plus insertion point for missing keys.
    fn find(&self, section: &str, key: &str) -> (Option<Range<usize>>, Option<usize>) {
        let mut range = None;
        let mut insertion = None;
        let mut offset = 0;
        let mut first_key = false;
        let mut active = false;
        let section = normalize(section);
        let key = normalize(key);
        for raw in self.text.split_inclusive('\n') {
            let line = content(raw);
            if let Some(heading) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = normalize(heading) == section;
                first_key = true;
            } else if active
                && first_key
                && let Some((name, value)) = line.split_once('=')
                && normalize(name) == key
            {
                let start = offset + raw.find('=').unwrap_or_default() + 1 + value.len()
                    - value.trim_start().len();
                range = Some(start..start + value.trim().len());
                first_key = false;
            }
            offset += raw.len();
            if active {
                insertion = Some(offset);
            }
        }
        (range, insertion)
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.find(section, key).0.and_then(|r| self.text.get(r))
    }
    /// Migrate OpenBVE's device capability cache to a single user preference.
    /// Keep comments, other sections and unrecognized extension keys intact.
    pub fn canonical_filtering(&mut self) -> Result<()> {
        let mut level = 16u8;
        let mut quality = false;
        self.text = self
            .text
            .split_inclusive('\n')
            .filter(|raw| {
                let line = content(raw);
                if let Some(section) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                    quality = section.trim().eq_ignore_ascii_case("quality");
                }
                if quality && let Some((k, v)) = line.split_once('=') {
                    match normalize(k).as_str() {
                        "anisotropicfilteringlevel" => {
                            if let Ok(n @ 1..=16) = v.trim().parse::<u8>() {
                                level = n;
                            }
                            return false;
                        }
                        "anisotropicfilteringmaximum" => return false,
                        _ => {}
                    }
                }
                true
            })
            .collect();
        self.set("quality", "anisotropicFilteringLevel", &level.to_string())
    }
    pub fn set(&mut self, section: &str, key: &str, value: &str) -> Result<()> {
        if [section, key]
            .iter()
            .any(|s| s.trim().is_empty() || s.contains(['\r', '\n', '[', ']', '=', ';']))
            || value.contains(['\r', '\n', ';'])
        {
            return Err(invalid("invalid option name or value"));
        }
        let (span, insertion) = self.find(section, key);
        if let Some(r) = span {
            self.text.replace_range(r, value);
        } else {
            let eol = if self.text.contains('\n') && !self.text.contains("\r\n") {
                "\n"
            } else {
                "\r\n"
            };
            let at = insertion.unwrap_or(self.text.len());
            let mut extra = String::new();
            if at > 0 && !self.text[..at].ends_with(['\n', '\u{feff}']) {
                extra.push_str(eol);
            }
            if insertion.is_none() {
                extra.push_str(&format!("[{section}]{eol}"));
            }
            extra.push_str(&format!("{key} = {value}{eol}"));
            self.text.insert_str(at, &extra);
        }
        Ok(())
    }
    /// Classic recentlyUsedRoutes and recentlyUsedTrains store one raw
    /// unquoted path per line. Read and replace only those list entries.
    pub fn recent(&self, section: &str) -> Vec<std::path::PathBuf> {
        let mut active = false;
        let mut paths = Vec::new();
        for raw in self.text.lines() {
            let line = content(raw);
            if let Some(heading) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = heading.eq_ignore_ascii_case(section);
            } else if active && !line.is_empty() {
                paths.push(line.into());
            }
        }
        paths
    }
    /// OpenBVE/System/Options.cs stores enabled input DLLs as bare filenames.
    pub fn toggle_input_plugin(&mut self, name: &str) -> Result<()> {
        if name.contains(['/', '\\', '\r', '\n', ';', '[', ']'])
            || !name.to_ascii_lowercase().ends_with(".dll")
        {
            return Err(invalid("input plugin name"));
        }
        let section = "enableInputDevicePlugins";
        let mut active = false;
        let mut found = false;
        let mut text = String::new();
        for row in self.text.split_inclusive('\n') {
            let line = content(row);
            if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = s.eq_ignore_ascii_case(section);
            } else if active && line.eq_ignore_ascii_case(name) {
                found = true;
                continue;
            }
            text.push_str(row);
        }
        if !found {
            let pos = self.find(section, "").1;
            let end = pos.unwrap_or(text.len());
            let mut extra = String::new();
            if end != 0 && !text[..end].ends_with('\n') {
                extra.push_str("\r\n");
            }
            if pos.is_none() {
                extra.push_str("[enableInputDevicePlugins]\r\n");
            }
            extra.push_str(name);
            extra.push_str("\r\n");
            text.insert_str(end, &extra);
        }
        self.text = text;
        Ok(())
    }
    pub fn remember(&mut self, section: &str, path: &Path) -> Result<()> {
        let name = path
            .to_str()
            .ok_or_else(|| invalid("non-UTF8 recent entry"))?;
        if !["recentlyUsedRoutes", "recentlyUsedTrains"].contains(&section)
            || name.contains(['\n', '\r', ';'])
            || name.starts_with('[')
        {
            return Err(invalid("invalid history entry"));
        }
        let mut entries = self.recent(section);
        entries.retain(|p| p != path);
        entries.insert(0, path.to_owned());
        let eol = if self.text.contains('\n') && !self.text.contains("\r\n") {
            "\n"
        } else {
            "\r\n"
        };
        let block = entries
            .iter()
            .take(10)
            .map(|p| format!("{}{eol}", p.display()))
            .collect::<String>();
        let mut active = false;
        let mut inserted = false;
        let mut next = String::new();
        for raw in self.text.split_inclusive('\n') {
            let line = content(raw);
            if let Some(heading) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                active = heading.eq_ignore_ascii_case(section);
                next.push_str(raw);
                if active && !inserted {
                    if !raw.ends_with('\n') {
                        next.push_str(eol);
                    }
                    next.push_str(&block);
                    inserted = true;
                }
            } else if !active || line.is_empty() {
                next.push_str(raw);
            }
        }
        if !inserted {
            if !next.is_empty() && !next.ends_with('\n') {
                next.push_str(eol);
            }
            next.push_str(&format!("[{section}]{eol}{block}"));
        }
        self.text = next;
        Ok(())
    }
    pub fn graphics(&self) -> GraphicsOptions {
        let mut graphics = GraphicsOptions::default();
        if let Some(backend) = self.get("display", "Graphics Backend") {
            graphics.backend = backend.to_owned();
        }
        if let Some(adapter) = self.get("display", "GPU Adapter") {
            graphics.adapter = adapter.to_owned();
        }
        if let Some(rt) = self.get("quality", "Ray Tracing") {
            graphics.ray_tracing = rt.to_owned();
        }
        graphics.vram_mib = self
            .get("quality", "VRAM Budget")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        graphics
    }
    pub fn set_graphics(&mut self, g: &GraphicsOptions) -> Result<()> {
        let mut next = self.clone();
        next.set("display", "Graphics Backend", &g.backend)?;
        next.set("display", "GPU Adapter", &g.adapter)?;
        next.set("quality", "Ray Tracing", &g.ray_tracing)?;
        next.set("quality", "VRAM Budget", &g.vram_mib.to_string())?;
        *self = next;
        Ok(())
    }
}
