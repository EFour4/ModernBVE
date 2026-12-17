//! OpenBVE/Graphics/HUD/HUD{,.Element}.cs. Retain repeated elements,
//! images for every slice, and extra fields for custom skins.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct HudElement {
    pub subject: String,
    /// Individual lamp extension. Plain "ats" is the legacy automatic group.
    pub ats: Option<u8>,
    pub position: [f32; 2],
    pub alignment: [i8; 2],
    pub text_position: [f32; 2],
    pub text_alignment: [i8; 2],
    pub text_size: u8,
    pub text_shadow: bool,
    pub text: String,
    pub text_color: [u8; 4],
    pub back_color: [u8; 4],
    pub overlay_color: [u8; 4],
    pub value: [f32; 2],
    pub transition: u8,
    pub transition_vector: [f32; 2],
    pub images: BTreeMap<String, Vec<String>>,
    pub extra: BTreeMap<String, String>,
}

impl Default for HudElement {
    fn default() -> Self {
        Self {
            subject: "unknown".into(),
            ats: None,
            position: [0.; 2],
            alignment: [-1, -1],
            text_position: [0.; 2],
            text_alignment: [-1, 0],
            text_size: 0,
            text_shadow: true,
            text: String::new(),
            text_color: [255; 4],
            back_color: [255; 4],
            overlay_color: [255; 4],
            value: [0.; 2],
            transition: 0,
            transition_vector: [0.; 2],
            images: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

fn color(value: &str) -> Result<[u8; 4]> {
    // Colors.Color32.cs: TryParseHexColor ignores a valid fourth hex byte.
    if let Some(hex) = value.strip_prefix('#') {
        let mut rgba = [0, 0, 255, 255];
        for (index, pair) in hex
            .trim_start()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .take(4)
            .enumerate()
        {
            rgba[index] = std::str::from_utf8(pair)
                .ok()
                .and_then(|s| u8::from_str_radix(s, 16).ok())
                .ok_or_else(|| invalid("HUD hex color"))?;
        }
        rgba[3] = 255;
        return Ok(rgba);
    }
    let mut rgba = [255; 4];
    for (out, field) in rgba.iter_mut().zip(value.split(',')) {
        if let Ok(byte) = field.trim().parse::<f64>()
            && (0.0..=255.0).contains(&byte)
        {
            *out = byte as u8;
        }
    }
    Ok(rgba)
}

pub fn read_hud(path: &Path) -> Result<Vec<HudElement>> {
    parse_hud(&read(path)?)
}
pub fn parse_hud(text: &str) -> Result<Vec<HudElement>> {
    let mut elements = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = content(line);
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("[element]") {
            elements.push(HudElement::default());
            continue;
        }
        let malformed = || invalid(format!("HUD line {}: {line}", i + 1));
        let element = elements.last_mut().ok_or_else(malformed)?;
        let (key, value) = line.split_once('=').ok_or_else(malformed)?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        let fields = || value.split(',').map(str::trim);
        let vector = || -> Result<[f32; 2]> {
            let mut numbers = [0.; 2];
            for (field, out) in fields().zip(numbers.iter_mut()) {
                *out = field
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(malformed)?;
            }
            Ok(numbers)
        };
        let alignment = || vector().map(|v| v.map(|n| i8::from(n > 0.) - i8::from(n < 0.)));
        match key.as_str() {
            "subject" => {
                element.subject = value.to_ascii_lowercase();
                element.ats = element
                    .subject
                    .strip_prefix("ats")
                    .and_then(|s| s.parse().ok());
            }
            "position" => element.position = vector()?,
            "alignment" => element.alignment = alignment()?,
            "textposition" => element.text_position = vector()?,
            "textalignment" => element.text_alignment = alignment()?,
            "textsize" => {
                element.text_size = value.parse::<u8>().ok().filter(|s| *s <= 5).unwrap_or(2)
            }
            "textshadow" => {
                element.text_shadow = value.parse::<i32>().map_err(|_| malformed())? != 0
            }
            "text" => element.text = value.into(),
            "backcolor" => element.back_color = color(value)?,
            "textcolor" => element.text_color = color(value)?,
            "overlaycolor" => element.overlay_color = color(value)?,
            "value" => element.value = vector()?,
            "transitionvector" => element.transition_vector = vector()?,
            "transition" => {
                element.transition = match value.to_ascii_lowercase().as_str() {
                    "none" => 0,
                    "move" => 1,
                    "fade" => 2,
                    "moveandfade" => 3,
                    _ => value.parse().map_err(|_| malformed())?,
                }
            }
            "topleft" | "topmiddle" | "topright" | "centerleft" | "centermiddle"
            | "centerright" | "bottomleft" | "bottommiddle" | "bottomright" => {
                element
                    .images
                    .insert(key, fields().map(String::from).collect());
            }
            _ => {
                element.extra.insert(key, value.into());
            }
        }
    }
    Ok(elements)
}
