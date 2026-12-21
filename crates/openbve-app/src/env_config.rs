//! Out-of-tree per-route environment & compass configuration (`Settings/route-environment.toml`).
//!
//! Stores per-route departure heading, latitude/longitude, and prompt preferences exclusively
//! under ModernBVE's `Settings/` directory so `LegacyContent` remains strictly read-only.

use anyhow::Result;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// Per-route astronomical and compass heading override stored in `Settings/route-environment.toml`.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteEnvEntry {
    pub path: String,
    /// When `true` (default for unconfigured routes), retain the route's authored `Light.Direction`.
    pub use_route_light: bool,
    /// Departure compass bearing in degrees (`0 = North, 90 = East, 180 = South, 270 = West`).
    pub heading_deg: f64,
    /// Geographical latitude in degrees (`-90..=90`, default Hong Kong `22.3`).
    pub latitude: f64,
    /// Geographical longitude in degrees (`-180..=180`, default Hong Kong `114.2`).
    pub longitude: f64,
    /// Optional reminder flag for UI heading prompt (never blocks CLI/automated runs).
    pub ask_heading: bool,
}

impl Default for RouteEnvEntry {
    fn default() -> Self {
        Self {
            path: String::new(),
            use_route_light: true,
            heading_deg: 0.0,
            latitude: 22.3,
            longitude: 114.2,
            ask_heading: false,
        }
    }
}

/// Collection of per-route environment entries persisted under `Settings/route-environment.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteEnvironmentStore {
    entries: BTreeMap<String, RouteEnvEntry>,
}

impl RouteEnvironmentStore {
    /// Default file location inside ModernBVE's writable `Settings/` directory.
    pub fn default_path() -> PathBuf {
        crate::ui::settings().join("route-environment.toml")
    }

    /// Stable 16-hex-char BLAKE3 key derived from the normalized route path.
    pub fn route_key(route_path: &Path) -> String {
        let hash = openbve_formats::derived_cache::canonical_path_hash(route_path);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(16);
        for &b in &hash[..8] {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        out
    }

    pub fn load_default() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Self {
        let mut store = Self::default();
        let mut current_key: Option<String> = None;
        for raw_line in text.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let header = line[1..line.len() - 1].trim();
                current_key = parse_route_section_header(header);
                if let Some(key) = &current_key {
                    store.entries.entry(key.clone()).or_default();
                }
                continue;
            }
            let Some(key) = current_key.as_ref() else {
                continue;
            };
            let Some((lhs, rhs)) = line.split_once('=') else {
                continue;
            };
            let field = lhs.trim();
            let val = rhs.trim();
            let entry = store.entries.entry(key.clone()).or_default();
            match field {
                "path" => entry.path = unquote_toml_string(val),
                "use_route_light" => entry.use_route_light = val.eq_ignore_ascii_case("true"),
                "heading_deg" => {
                    if let Ok(v) = val.parse::<f64>()
                        && v.is_finite()
                    {
                        entry.heading_deg = openbve_math::normalize_heading_deg(v);
                    }
                }
                "latitude" => {
                    if let Ok(v) = val.parse::<f64>()
                        && v.is_finite()
                    {
                        entry.latitude = v.clamp(-89.9, 89.9);
                    }
                }
                "longitude" => {
                    if let Ok(v) = val.parse::<f64>()
                        && v.is_finite()
                    {
                        entry.longitude = v.clamp(-180.0, 180.0);
                    }
                }
                "ask_heading" => entry.ask_heading = val.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
        store
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from(
            "# ModernBVE per-route environment & departure compass settings.\n\
             # Stored strictly under Settings/ so LegacyContent stays read-only.\n\n",
        );
        for (key, entry) in &self.entries {
            out.push_str(&format!("[routes.\"{}\"]\n", escape_toml(key)));
            if !entry.path.is_empty() {
                out.push_str(&format!("path = \"{}\"\n", escape_toml(&entry.path)));
            }
            out.push_str(&format!("use_route_light = {}\n", entry.use_route_light));
            out.push_str(&format!(
                "heading_deg = {:.2}\n",
                openbve_math::normalize_heading_deg(entry.heading_deg)
            ));
            out.push_str(&format!("latitude = {:.4}\n", entry.latitude));
            out.push_str(&format!("longitude = {:.4}\n", entry.longitude));
            out.push_str(&format!("ask_heading = {}\n\n", entry.ask_heading));
        }
        out
    }

    pub fn save_default(&self) -> Result<()> {
        self.save_to(&Self::default_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        openbve_rhi::cache::write_atomic(path, self.serialize().as_bytes())?;
        Ok(())
    }

    pub fn get(&self, route_path: &Path) -> Option<&RouteEnvEntry> {
        let key = Self::route_key(route_path);
        self.entries.get(&key)
    }

    pub fn get_or_default(&self, route_path: &Path) -> RouteEnvEntry {
        self.get(route_path)
            .cloned()
            .unwrap_or_else(|| RouteEnvEntry {
                path: normalize_display_path(route_path),
                ..Default::default()
            })
    }

    pub fn set(&mut self, route_path: &Path, mut entry: RouteEnvEntry) {
        if entry.path.is_empty() {
            entry.path = normalize_display_path(route_path);
        }
        entry.heading_deg = openbve_math::normalize_heading_deg(entry.heading_deg);
        entry.latitude = entry.latitude.clamp(-89.9, 89.9);
        entry.longitude = entry.longitude.clamp(-180.0, 180.0);
        let key = Self::route_key(route_path);
        self.entries.insert(key, entry);
    }
}

fn normalize_display_path(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
}

fn parse_route_section_header(header: &str) -> Option<String> {
    let rest = header.strip_prefix("routes.")?;
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(unquote_toml_string(trimmed))
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_string(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        trimmed.to_string()
    }
}

fn escape_toml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_environment_toml_roundtrips_without_touching_content_tree() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let content_dir = dir
            .path()
            .join("LegacyContent")
            .join("Railway")
            .join("Route");
        fs::create_dir_all(&content_dir)?;
        let route_file = content_dir.join("TMLDN 20144.csv");
        fs::write(&route_file, b"With Track\n0, .Rail 0;0;0\n")?;
        let orig_mtime = fs::metadata(&route_file)?.modified()?;

        let settings_toml = dir.path().join("Settings").join("route-environment.toml");
        let mut store = RouteEnvironmentStore::default();
        store.set(
            &route_file,
            RouteEnvEntry {
                path: String::new(),
                use_route_light: false,
                heading_deg: 270.0,
                latitude: 22.3,
                longitude: 114.2,
                ask_heading: false,
            },
        );
        store.save_to(&settings_toml)?;

        // Verify sidecar lives exclusively in Settings/, never beside the route.
        let sidecars: Vec<_> = fs::read_dir(&content_dir)?
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(sidecars.len(), 1);
        assert_eq!(fs::metadata(&route_file)?.modified()?, orig_mtime);

        // Reload and verify exact values.
        let reloaded = RouteEnvironmentStore::load_from(&settings_toml);
        let entry = reloaded
            .get(&route_file)
            .ok_or_else(|| anyhow::anyhow!("missing saved route entry"))?;
        assert!(!entry.use_route_light);
        assert!((entry.heading_deg - 270.0).abs() < 1e-6);
        assert!((entry.latitude - 22.3).abs() < 1e-6);
        assert!((entry.longitude - 114.2).abs() < 1e-6);
        assert!(!entry.ask_heading);
        Ok(())
    }
}
