//! Out-of-tree luminaire and material rule engine (`Settings/lighting-rules.toml`).
//!
//! Stores user- and route-author-editable material/emitter rules strictly inside
//! ModernBVE's `Settings/` directory so `LegacyContent` stays 100% read-only.

use anyhow::{Context, Result};
use openbve_formats::Material;
use openbve_render::{EmitterOverride, Finish, MaterialState};
use std::path::Path;
use std::sync::OnceLock;

/// Default commented `Settings/lighting-rules.toml` written automatically when absent.
pub const DEFAULT_LIGHTING_RULES_TOML: &str = r#"# ModernBVE Luminaire & Material Lighting Rules
# Stored out-of-tree under Settings/lighting-rules.toml (LegacyContent is never modified).
#
# Supported rule kinds:
#   - "suppress_legacy_glow" : marks fake additive/alpha glow halo sheets for physical-light cleanup
#   - "emitter_strip"        : linear fluorescent / platform light strip
#   - "emitter_point"        : tunnel / bollard / point luminaire
#   - "signal_glow"          : trackside signal aspect lens emitter
#   - "material_hint"        : surface finish hint ("rail_steel", "wet_platform", "glass_windscreen", "emissive_display")
#
# Patterns in `match` use case-insensitive wildcards (* and ?) against normalized mesh & texture paths.

[[rule]]
match = ["*lightglow*", "*lighthalo*", "*light_glow*", "*light_halo*", "*lightcone*", "*lightbeam*"]
kind = "suppress_legacy_glow"

[[rule]]
match = ["*fluorescent*", "*platform*light*", "*station*lamp*", "*ceiling*light*"]
kind = "emitter_strip"
color_kelvin = 4500
intensity = 1.15
capsule_length = 1.4
housing_cutoff = 0.35
radius = 14.0

[[rule]]
match = ["*tunnel*light*", "*tunnel*lamp*", "*sub*lamp*"]
kind = "emitter_point"
color_kelvin = 3200
intensity = 0.85
radius = 12.0

[[rule]]
match = ["*signal*aspect*", "*signal*lens*"]
kind = "signal_glow"
intensity = 1.35
radius = 10.0

[[rule]]
match = ["*railhead*", "*railtop*", "*railsteel*", "*rail_top*"]
kind = "material_hint"
hint = "rail_steel"

[[rule]]
match = ["*platform*floor*", "*platform*tile*", "*concourse*floor*"]
kind = "material_hint"
hint = "wet_platform"

[[rule]]
match = ["*windscreen*", "*windshield*", "*cab*glass*"]
kind = "material_hint"
hint = "glass_windscreen"

[[rule]]
match = ["*tgmt*", "*seltrac*", "*tims*", "*tms_screen*", "*hmi*", "*speedometer*"]
kind = "material_hint"
hint = "emissive_display"
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialHintKind {
    RailSteel,
    WetPlatform,
    GlassWindscreen,
    EmissiveDisplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleKind {
    EmitterStrip,
    EmitterPoint,
    SignalGlow,
    SuppressLegacyGlow,
    MaterialHint(MaterialHintKind),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LightingRule {
    pub patterns: Vec<String>,
    pub kind: RuleKind,
    pub color_rgb: Option<[f32; 3]>,
    pub intensity: f32,
    pub capsule_length: f32,
    pub housing_cutoff: f32,
    pub radius: f32,
}

#[derive(Clone, Debug, Default)]
pub struct LightingRules {
    rules: Vec<LightingRule>,
}

static GLOBAL_RULES: OnceLock<LightingRules> = OnceLock::new();

/// Process-wide loaded rules from `Settings/lighting-rules.toml` (auto-created if absent).
pub fn global() -> &'static LightingRules {
    GLOBAL_RULES.get_or_init(LightingRules::load_or_create)
}

impl LightingRules {
    /// Load `Settings/lighting-rules.toml`, writing the commented default file atomically if missing.
    pub fn load_or_create() -> Self {
        let path = crate::ui::settings().join("lighting-rules.toml");
        Self::load_or_create_at(&path).unwrap_or_else(|_| Self::parse(DEFAULT_LIGHTING_RULES_TOML))
    }

    /// Load or auto-create a lighting rules file at an explicit path (never touches LegacyContent).
    pub fn load_or_create_at(path: &Path) -> Result<Self> {
        if !path.is_file() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("toml.tmp");
            if std::fs::write(&tmp, DEFAULT_LIGHTING_RULES_TOML).is_ok()
                && std::fs::rename(&tmp, path).is_err()
            {
                let _ = std::fs::copy(&tmp, path);
                let _ = std::fs::remove_file(&tmp);
            }
            return Ok(Self::parse(DEFAULT_LIGHTING_RULES_TOML));
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read lighting rules {}", path.display()))?;
        Ok(Self::parse(&text))
    }

    /// Parse TOML `[[rule]]` blocks cleanly without external crate dependencies.
    pub fn parse(toml: &str) -> Self {
        let mut rules = Vec::new();
        let mut current: Option<DraftRule> = None;

        for raw_line in toml.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line == "[[rule]]" {
                if let Some(done) = current.take().and_then(DraftRule::finish) {
                    rules.push(done);
                }
                current = Some(DraftRule::default());
                continue;
            }
            let Some(draft) = current.as_mut() else {
                continue;
            };
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            match key {
                "match" | "patterns" => {
                    draft.patterns = parse_string_list(val);
                }
                "kind" => {
                    draft.kind = unquote(val).to_ascii_lowercase();
                }
                "hint" => {
                    draft.hint = unquote(val).to_ascii_lowercase();
                }
                "color_kelvin" => {
                    if let Ok(k) = val.parse::<f32>()
                        && k.is_finite()
                        && k > 500.0
                    {
                        draft.color_rgb = Some(kelvin_to_rgb(k));
                    }
                }
                "color_rgb" => {
                    if let Some(rgb) = parse_vec3(val) {
                        draft.color_rgb = Some(rgb);
                    }
                }
                "intensity" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        draft.intensity = v;
                    }
                }
                "capsule_length" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        draft.capsule_length = v;
                    }
                }
                "housing_cutoff" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        draft.housing_cutoff = v;
                    }
                }
                "radius" => {
                    if let Ok(v) = val.parse::<f32>()
                        && v.is_finite()
                    {
                        draft.radius = v;
                    }
                }
                _ => {}
            }
        }
        if let Some(done) = current.take().and_then(DraftRule::finish) {
            rules.push(done);
        }
        Self { rules }
    }

    /// Number of loaded rules.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Apply all matching rules to a `MaterialState` using the mesh source path and texture names.
    pub fn apply(&self, source_path: Option<&Path>, raw: &Material, state: &mut MaterialState) {
        if self.rules.is_empty() {
            return;
        }
        let mut candidates: Vec<String> = Vec::with_capacity(3);
        if let Some(p) = source_path {
            candidates.push(normalize_match_path(&p.to_string_lossy()));
        }
        if let Some(day) = &raw.daytime {
            candidates.push(normalize_match_path(day));
        }
        if let Some(night) = &raw.nighttime {
            candidates.push(normalize_match_path(night));
        }
        if candidates.is_empty() {
            return;
        }

        for rule in &self.rules {
            let matched = rule
                .patterns
                .iter()
                .any(|pat| candidates.iter().any(|cand| glob_match(pat, cand)));
            if !matched {
                continue;
            }
            match rule.kind {
                RuleKind::SuppressLegacyGlow => {
                    state.set_glow_sheet(true);
                    state.finish = Finish::Protected;
                }
                RuleKind::MaterialHint(MaterialHintKind::RailSteel) => {
                    state.finish = Finish::Steel;
                    state.roughness = state.roughness.min(0.16);
                }
                RuleKind::MaterialHint(MaterialHintKind::WetPlatform) => {
                    state.finish = Finish::Masonry;
                    state.roughness = state.roughness.min(0.84);
                }
                RuleKind::MaterialHint(MaterialHintKind::GlassWindscreen) => {
                    state.finish = Finish::Glass;
                    state.roughness = state.roughness.min(0.10);
                }
                RuleKind::MaterialHint(MaterialHintKind::EmissiveDisplay) => {
                    state.finish = Finish::Protected;
                    state.roughness = 1.0;
                }
                RuleKind::EmitterStrip => {
                    state.finish = Finish::Fixture;
                    state.emitter = Some(EmitterOverride {
                        color: rule.color_rgb.unwrap_or([0.0; 3]),
                        intensity: rule.intensity,
                        radius: rule.radius,
                        capsule_length: rule.capsule_length.max(0.4),
                        housing_cutoff: rule.housing_cutoff,
                    });
                }
                RuleKind::EmitterPoint | RuleKind::SignalGlow => {
                    state.finish = Finish::Fixture;
                    state.emitter = Some(EmitterOverride {
                        color: rule.color_rgb.unwrap_or([0.0; 3]),
                        intensity: rule.intensity,
                        radius: rule.radius,
                        capsule_length: -1.0,
                        housing_cutoff: rule.housing_cutoff,
                    });
                }
            }
        }
    }
}

#[derive(Default)]
struct DraftRule {
    patterns: Vec<String>,
    kind: String,
    hint: String,
    color_rgb: Option<[f32; 3]>,
    intensity: f32,
    capsule_length: f32,
    housing_cutoff: f32,
    radius: f32,
}

impl DraftRule {
    fn finish(self) -> Option<LightingRule> {
        if self.patterns.is_empty() {
            return None;
        }
        let kind = match self.kind.as_str() {
            "emitter_strip" => RuleKind::EmitterStrip,
            "emitter_point" => RuleKind::EmitterPoint,
            "signal_glow" => RuleKind::SignalGlow,
            "suppress_legacy_glow" => RuleKind::SuppressLegacyGlow,
            "material_hint" => {
                let h = match self.hint.as_str() {
                    "rail_steel" => MaterialHintKind::RailSteel,
                    "wet_platform" => MaterialHintKind::WetPlatform,
                    "glass_windscreen" => MaterialHintKind::GlassWindscreen,
                    "emissive_display" => MaterialHintKind::EmissiveDisplay,
                    _ => return None,
                };
                RuleKind::MaterialHint(h)
            }
            _ => return None,
        };
        Some(LightingRule {
            patterns: self.patterns,
            kind,
            color_rgb: self.color_rgb,
            intensity: if self.intensity > 0.0 {
                self.intensity
            } else {
                1.0
            },
            capsule_length: self.capsule_length,
            housing_cutoff: self.housing_cutoff,
            radius: self.radius,
        })
    }
}

fn normalize_match_path(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_string_list(val: &str) -> Vec<String> {
    let trimmed = val.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        trimmed[1..trimmed.len() - 1]
            .split(',')
            .map(unquote)
            .map(|s| normalize_match_path(&s))
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        let single = normalize_match_path(&unquote(trimmed));
        if single.is_empty() {
            Vec::new()
        } else {
            vec![single]
        }
    }
}

fn parse_vec3(val: &str) -> Option<[f32; 3]> {
    let inner = val.trim().strip_prefix('[')?.strip_suffix(']')?;
    let mut nums = inner
        .split(',')
        .map(|s| s.trim().parse::<f32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if nums.len() != 3 || !nums.iter().all(|v| v.is_finite()) {
        return None;
    }
    for v in &mut nums {
        *v = v.clamp(0.0, 2.0);
    }
    Some([nums[0], nums[1], nums[2]])
}

/// Convert correlated color temperature (`1500..=12000 K`) to normalized sRGB `[0..1]`.
pub fn kelvin_to_rgb(kelvin: f32) -> [f32; 3] {
    let temp = (kelvin.clamp(1500.0, 12_000.0)) / 100.0;
    let r = if temp <= 66.0 {
        255.0
    } else {
        329.698_73 * (temp - 60.0).powf(-0.133_204_76)
    };
    let g = if temp <= 66.0 {
        99.470_8 * temp.ln() - 161.119_57
    } else {
        288.122_16 * (temp - 60.0).powf(-0.075_514_85)
    };
    let b = if temp >= 66.0 {
        255.0
    } else if temp <= 19.0 {
        0.0
    } else {
        138.517_73 * (temp - 10.0).ln() - 305.044_8
    };
    [
        (r / 255.0).clamp(0.0, 1.0),
        (g / 255.0).clamp(0.0, 1.0),
        (b / 255.0).clamp(0.0, 1.0),
    ]
}

/// Linear-time case-insensitive wildcard matcher supporting `*` and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pat: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let txt: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_and_kelvin_behave_accurately() {
        assert!(glob_match(
            "*lightglow*",
            "Railway/Object/TML/LightGlow01.png"
        ));
        assert!(glob_match("*rail?top*", "objects/rail_top.bmp"));
        assert!(!glob_match(
            "*lightglow*",
            "Railway/Object/TML/PlatformWall.png"
        ));

        let warm = kelvin_to_rgb(2700.0);
        let cool = kelvin_to_rgb(6500.0);
        assert!(warm[0] > warm[2] + 0.35, "2700K should be warm: {warm:?}");
        assert!(cool[2] > 0.90, "6500K should be neutral/cool: {cool:?}");
    }

    #[test]
    fn default_rules_auto_create_and_apply_all_five_kinds() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lighting-rules.toml");
        assert!(!path.exists());
        let rules = LightingRules::load_or_create_at(&path)?;
        assert!(
            path.is_file(),
            "default lighting-rules.toml must be auto-created"
        );
        assert!(rules.len() >= 8);

        // 1. suppress_legacy_glow
        let raw_glow = Material {
            daytime: Some("Objects/Station/TML_LightGlow_02.png".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_glow, None, None);
        st.set_glow_sheet(false);
        rules.apply(None, &raw_glow, &mut st);
        assert!(st.is_glow_sheet());
        assert_eq!(st.finish, Finish::Protected);

        // 2. emitter_strip
        let raw_strip = Material {
            daytime: Some("Objects/Station/Fluorescent_Tube.png".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_strip, None, None);
        rules.apply(None, &raw_strip, &mut st);
        assert_eq!(st.finish, Finish::Fixture);
        let em = st.emitter.context("expected emitter_strip override")?;
        assert!(em.capsule_length > 1.0);
        assert!(em.housing_cutoff > 0.2);
        assert!(em.radius >= 12.0);

        // 3. emitter_point & signal_glow
        let raw_sig = Material {
            daytime: Some("Objects/Signals/Signal_Aspect_Green.png".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_sig, None, None);
        rules.apply(None, &raw_sig, &mut st);
        assert_eq!(st.finish, Finish::Fixture);
        let em = st.emitter.context("expected signal_glow override")?;
        assert!(em.capsule_length < 0.0, "signal_glow must be point emitter");

        // 4. material_hint: rail_steel, glass_windscreen, emissive_display
        let raw_rail = Material {
            daytime: Some("Track/rail_top_clean.bmp".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_rail, None, None);
        rules.apply(None, &raw_rail, &mut st);
        assert_eq!(st.finish, Finish::Steel);

        let raw_glass = Material {
            daytime: Some("Train/Cab_Glass_Front.png".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_glass, None, None);
        rules.apply(None, &raw_glass, &mut st);
        assert_eq!(st.finish, Finish::Glass);

        let raw_hmi = Material {
            daytime: Some("Train/TGMT_Display.png".into()),
            ..Default::default()
        };
        let mut st = MaterialState::new(&raw_hmi, None, None);
        rules.apply(None, &raw_hmi, &mut st);
        assert_eq!(st.finish, Finish::Protected);

        Ok(())
    }
}
