//! BVE train configuration files. Parses decoded text, preserves unknown
//! directives, and delays texture and sound lookup until asset loading.
//! See Plugins/Formats.OpenBve/CFG/ConfigFile.cs and Block.cs.
mod panel;
mod sound;
mod supervision;
use crate::{
    FormatError, ResolvedAssetPath,
    encoding::{TextEncoding, read_text},
    vfs::AssetVfs,
};
pub use panel::*;
pub use sound::*;
use std::{collections::BTreeMap, path::Path};
pub use supervision::*;

/// Normalized values plus complete source rows (including duplicates).
#[derive(Default, Debug, Clone)]
pub struct Block {
    pub line: usize,
    pub section: String,
    pub values: BTreeMap<String, String>,
    pub rows: Vec<String>,
}
impl Block {
    fn warn_unknown(&self, warnings: &mut Vec<String>, keys: &str) {
        for key in self.values.keys() {
            if !keys.split_whitespace().any(|s| s == key) {
                warnings.push(format!("line {}: unknown key {key}", self.line));
            }
        }
    }
}
fn normalize(s: &str) -> String {
    s.trim().replace(' ', "").to_ascii_lowercase()
}
fn blocks(source: &str, header: bool) -> (Vec<Block>, Vec<String>) {
    let mut blocks = Vec::<Block>::new();
    let mut warnings = Vec::new();
    let mut version = !header;
    for (i, line) in source.trim_start_matches('\u{feff}').lines().enumerate() {
        let line_no = i + 1;
        let line = line.split(';').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if blocks.is_empty() && header && line.eq_ignore_ascii_case("version 1.0") {
            version = true;
            continue;
        }
        if let Some(title) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            blocks.push(Block {
                line: line_no,
                section: normalize(title),
                ..Block::default()
            });
            continue;
        }
        let Some(block) = blocks.last_mut() else {
            warnings.push(format!("line {line_no}: outside a block: {line}"));
            continue;
        };
        block.rows.push(line.into());
        let Some((a, b)) = line.split_once('=') else {
            warnings.push(format!("line {line_no}: missing '='"));
            continue;
        };
        let key = normalize(a);
        let key = match key.as_str() {
            "primaryrelease" => "primaryend",
            "secondaryrelease" => "secondaryend",
            "musicrelease" => "musicend",
            "背景" => "background",
            "形態" => "type",
            "針" | "hand" => "needle",
            "下針" | "lowerhand" => "lowerneedle",
            "上針" | "upperhand" => "upperneedle",
            "中心" => "center",
            "半径" => "radius",
            "ふた" => "cover",
            "単位" => "unit",
            "最大" => "maximum",
            "最小" => "minimum",
            "角度" => "angle",
            "atc半径" => "atcradius",
            "数字" => "number",
            "左上" => "corner",
            "点灯" => "turnon",
            "消灯" => "turnoff",
            "画像" => "image",
            "幅" => "width",
            _ => &key,
        };
        let index = a.trim().parse::<i32>().ok();
        if index.is_some_and(|n| n < 0) {
            warnings.push(format!("line {line_no}: negative index"));
            continue;
        }
        let key = index.map_or_else(|| key.to_owned(), |n| n.to_string());
        if block.values.contains_key(&key) {
            warnings.push(format!("line {line_no}: duplicate {key}"));
            if index.is_none() {
                continue;
            }
        }
        block.values.insert(key, b.trim().into());
    }
    if !version {
        warnings.push("expected Version 1.0".into());
    }
    (blocks, warnings)
}

/// ConfigFile.GetPath tries the original filename before appending .bmp.
pub fn resolve_asset(vfs: &AssetVfs, name: &str) -> Result<ResolvedAssetPath, FormatError> {
    let base = Path::new(".");
    let path = vfs.file(base, name)?;
    if !path.0.is_file() && Path::new(name).extension().is_none() {
        return vfs.file(base, &format!("{name}.bmp"));
    }
    Ok(path)
}

/// Plugin.cs prioritizes panel2.cfg among the CFG formats.
pub fn read_panel_cfg(train: &Path, encoding: Option<TextEncoding>) -> Result<Panel, FormatError> {
    read_panel_cfg_with_hacks(train, encoding, true)
}
pub fn read_panel_cfg_with_hacks(
    train: &Path,
    encoding: Option<TextEncoding>,
    hacks: bool,
) -> Result<Panel, FormatError> {
    let files = AssetVfs::new(train)?;
    let v2 = files.file(Path::new("."), "panel2.cfg")?;
    if v2.0.is_file() {
        return Ok(parse_panel2_with_hacks(
            &read_text(&v2.0, encoding)?.text,
            hacks,
        ));
    }
    let path = files.file(Path::new("."), "panel.cfg")?;
    Ok(parse_panel(&read_text(&path.0, encoding)?.text))
}

/// SoundCfg.Base falls back to BVE2 filename conventions without sound.cfg.
pub fn read_sound_cfg(
    train: &Path,
    encoding: Option<TextEncoding>,
) -> Result<SoundBank, FormatError> {
    let files = AssetVfs::new(train)?;
    let xml = files.file(Path::new("."), "sound.xml")?;
    let mut warning = None;
    if xml.0.is_file() {
        match read_text(&xml.0, None)
            .map_err(|e| e.to_string())
            .and_then(|src| sound::xml_bank(&src.text))
        {
            Ok(bank) => return Ok(bank),
            Err(error) => warning = Some(format!("sound.xml: {error}. Trying legacy sounds.")),
        }
    }
    let cfg = files.file(Path::new("."), "sound.cfg")?;
    if cfg.0.is_file() {
        let mut bank = parse_sound(&read_text(&cfg.0, encoding)?.text);
        bank.warnings.extend(warning);
        return Ok(bank);
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(train).map_err(|e| FormatError::io(train, e))? {
        let file = entry.map_err(|e| FormatError::io(train, e))?;
        if file.path().is_file() {
            names.push(file.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    let mut bank = bve2_sounds(names);
    bank.warnings.extend(warning);
    Ok(bank)
}

/// TrainManager/SafetySystems/Plugin/Plugin.Functions.cs, LoadCustomPlugin.
/// The threshold is in System.String UTF-16 code units, excluding CR/LF.
pub fn parse_ats(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    let flat = text.replace(['\r', '\n'], "");
    if flat.encode_utf16().count() > 260
        && let Some(path) = text
            .lines()
            .filter_map(|l| l.split(';').next())
            .map(str::trim)
            .find(|s| !s.is_empty())
    {
        return path.into();
    }
    flat
}
/// Resolve the plugin without loading or executing it.
pub fn read_ats(
    train: &Path,
    encoding: Option<TextEncoding>,
) -> Result<ResolvedAssetPath, FormatError> {
    let vfs = AssetVfs::new(train)?;
    let base = Path::new(".");
    let cfg = vfs.file(base, "ats.cfg")?;
    let text = read_text(&cfg.0, encoding)?;
    let name = parse_ats(&text.text);
    let mut plugin = vfs.file(base, &name)?;
    if !plugin.0.is_file()
        && text.encoding != TextEncoding::Windows1252
        && !(text.encoding == TextEncoding::Utf16Le && name.ends_with(".dll"))
    {
        let fallback = read_text(&cfg.0, Some(TextEncoding::Windows1252))?;
        plugin = vfs.file(base, &fallback.text.replace(['\r', '\n'], ""))?;
    }
    if !plugin.0.is_file() {
        return Err(FormatError::Path {
            path: plugin.0,
            message: "missing ATS plugin".into(),
        });
    }
    Ok(plugin)
}

/// PanelAnimatedXmlParser.cs resolves Include/FileName against the train folder.
pub fn animated_includes(
    path: &Path,
    folder: &Path,
) -> Result<Vec<std::path::PathBuf>, FormatError> {
    let src = read_text(path, None)?;
    let doc = roxmltree::Document::parse(&src.text).map_err(|e| {
        FormatError::parse(
            path,
            e.pos().row as usize,
            e.pos().col as usize,
            e.to_string(),
        )
    })?;
    let files = AssetVfs::new(folder)?;
    let mut paths = Vec::new();
    for panel in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("PanelAnimated"))
    {
        for include in panel.children().filter(|n| n.has_tag_name("Include")) {
            if let Some(name) = include
                .children()
                .find(|n| n.has_tag_name("FileName"))
                .and_then(|n| n.text())
            {
                paths.push(files.file(Path::new("."), name.trim())?.0);
            }
        }
    }
    Ok(paths)
}
