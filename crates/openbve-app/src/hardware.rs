//! Startup limits use the active adapter, never the marketing tier alone.
use crate::{Config, cli::Backend, debug, ui};
use openbve_rhi::HardwareCapabilities as Hw;
use std::sync::Mutex;
static ACTIVE: Mutex<Option<Hw>> = Mutex::new(None);
pub fn initial(c: &mut Config, h: Hw) -> anyhow::Result<()> {
    if !ui::settings().join("options.cfg").is_file() && c.get("quality", "preset").is_none() {
        preset(c, h, auto(h))?;
    }
    sanitize(c, h)
}
pub fn current() -> Hw {
    ACTIVE.lock().ok().and_then(|h| *h).unwrap_or_default()
}
pub fn activate(hw: Hw) {
    hw.activate();
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(hw);
    }
    debug::info(
        "rhi",
        format!(
            "{hw:?} pool={} MiB workers={}",
            hw.pool() >> 20,
            hw.workers()
        ),
    );
}
pub fn sdk(hw: Hw) -> ui::TemporalSupport {
    let mut sdk = ui::TemporalSupport::detect(&ui::install_dir());
    sdk.dlss &= hw.vendor_id == 0x10de && hw.hardware_rt;
    sdk.rr &= sdk.dlss;
    sdk.fg &= sdk.dlss && matches!(hw.architecture, "Ada" | "Blackwell");
    sdk
}
pub fn native(mut hw: Hw, backend: Backend) -> Hw {
    let sdk = sdk(hw);
    hw.dlss = backend == Backend::Dx12 && sdk.dlss;
    hw.rr = hw.dlss && sdk.rr;
    hw.fg = hw.dlss && sdk.fg;
    hw.mfg = hw.fg && sdk.advanced && hw.architecture == "Blackwell";
    hw.fsr = backend != Backend::Dx11;
    hw.fsr_fg = backend == Backend::Dx12 && sdk.fsr;
    hw
}
pub fn restrict(mut hw: Hw, backend: Backend) -> Hw {
    if backend == Backend::Dx11 {
        hw.hardware_rt = false;
        hw.fsr = false;
    }
    if backend != Backend::Dx12 {
        hw.fsr_fg = false;
        hw.dlss = false;
        hw.rr = false;
        hw.fg = false;
        hw.mfg = false;
    }
    hw
}
/// Coverage lanes rerun the compute rasterizer, including transparent bins.
/// Keep native pixel resolution and texture filtering on smaller boards.
pub fn coverage(h: Hw, requested: u32, classic: bool) -> u32 {
    if classic {
        return 1;
    }
    if requested > 1
        && [h.local_budget, h.dedicated]
            .into_iter()
            .any(|n| n > 0 && n <= 8 << 30)
    {
        debug::log(
            debug::Level::Warn,
            "render",
            format!(
                "Coverage {requested}x -> 1x for adapter budget {} MiB. Native texture filtering retained.",
                h.local_budget >> 20
            ),
        );
        return 1;
    }
    requested
}

#[test]
fn coverage_is_bounded_without_changing_saved_settings() {
    let mut h = Hw {
        dedicated: 8 << 30,
        ..Hw::default()
    };
    assert_eq!(coverage(h, 8, false), 1);
    h.dedicated = 16 << 30;
    h.local_budget = 14 << 30;
    assert_eq!(coverage(h, 8, false), 8);
    assert_eq!(coverage(h, 8, true), 1);
}

pub fn sanitize(c: &mut Config, h: Hw) -> anyhow::Result<()> {
    let original = c.clone();
    let mut change = |key: &str, value: &str| -> anyhow::Result<()> {
        let old = c.get("quality", key).unwrap_or_default();
        if old != value {
            debug::log(
                debug::Level::Warn,
                "rhi",
                format!("Hardware adjustment {key} {old:?} -> {value}"),
            );
            c.set("quality", key, value)?;
        }
        Ok(())
    };
    // Take an immutable snapshot for coupled checks before applying changes.
    apply_limits(&mut change, h, &original)
}
fn apply_limits(
    change: &mut impl FnMut(&str, &str) -> anyhow::Result<()>,
    h: Hw,
    c: &Config,
) -> anyhow::Result<()> {
    let get = |key| c.get("quality", key).unwrap_or_default();
    if !h.hardware_rt {
        if get("Graphics Mode").eq_ignore_ascii_case("Ray Traced")
            || matches!(
                get("Ray Tracing").to_ascii_lowercase().as_str(),
                "on" | "path"
            )
        {
            change("Graphics Mode", "Enhanced")?;
        }
        change("Ray Tracing", "Off")?;
    }
    let dlss = get("upscaler").starts_with("dl");
    if (dlss && !h.dlss) || (get("upscaler").starts_with("fsr") && !h.fsr) {
        change("upscaler", "native")?;
    }
    if !h.rr || !dlss || !h.hardware_rt || matches!(get("Graphics Mode"), "Classic" | "Enhanced") {
        if get("rayReconstruction") == "true" {
            change("rayReconstruction", "false")?;
        }
        if get("denoiser") == "rr" {
            change("denoiser", "auto")?;
        }
    }
    if matches!(get("frameGeneration"),"dlss" if !h.fg || get("upscaler").starts_with("fsr"))
        || matches!(get("frameGeneration"),"fsr3" if !h.fsr_fg || dlss)
    {
        change("frameGeneration", "off")?;
    }
    if (!h.mfg || get("frameGeneration") != "dlss" || get("upscaler").starts_with("fsr"))
        && matches!(get("multiplier"), "3" | "4")
    {
        change("multiplier", "2")?;
    }
    let limit = h.texture_budget() >> 20;
    if u64::from(c.graphics().vram_mib) > limit {
        change("VRAM Budget", &limit.to_string())?;
    }
    let shadow = get("shadowresolution");
    if h.constrained() && matches!(shadow, "Ultra" | "High" | "Medium") {
        change("shadowresolution", "Low")?;
    } else if h.local_budget <= 8 << 30 && matches!(shadow, "Ultra" | "High") {
        change("shadowresolution", "Medium")?;
    }
    if h.hardware_rt {
        let low = h.local_budget <= 8 << 30 || matches!(h.architecture, "Turing" | "RDNA2");
        let mid = matches!(h.architecture, "RDNA3" | "Ampere");
        for (key, small, medium, large) in [
            ("cutoutLayers", "16", "32", "48"),
            ("giBounces", "1", "2", "3"),
            ("spp", "1", "1", "1"),
        ] {
            if get(key).is_empty() {
                change(
                    key,
                    if low {
                        small
                    } else if mid {
                        medium
                    } else {
                        large
                    },
                )?;
            }
        }
    }
    Ok(())
}
#[test]
fn matrix() -> anyhow::Result<()> {
    use openbve_rhi::hardware::PROFILES;
    for (i, id) in PROFILES.iter().enumerate() {
        let o = crate::Options::parse(["--simulate-hw-profile", id].into_iter().map(Into::into))?;
        let h = o.hw.ok_or_else(|| anyhow::anyhow!("missing profile"))?;
        assert_eq!(o.session_flags().hw, Some(h));
        assert_eq!(
            (h.hardware_rt, h.dlss, h.fg, h.mfg),
            (matches!(i,3..=5|7..), i >= 7, i >= 9, i == 10)
        );
        assert_eq!(h.workers(), (h.logical / 3).clamp(1, 8));
        assert!(h.pool() <= h.dedicated * 52 / 100);
        let mut c = Config::parse(
            "[quality]\nGraphics Mode = Ray Traced\nRay Tracing = Path\nVRAM Budget = 24576\nupscaler = dlss4\nframeGeneration = dlss\nmultiplier = 4\nrayReconstruction = true",
        );
        sanitize(&mut c, h)?;
        let q = |k| c.get("quality", k);
        assert_eq!(q("Graphics Mode") == Some("Ray Traced"), h.hardware_rt);
        assert_eq!(q("multiplier") == Some("4"), h.mfg);
        assert_eq!(q("frameGeneration") == Some("dlss"), h.fg);
        assert_eq!(q("upscaler") == Some("dlss4"), h.dlss);
        assert!(u64::from(c.graphics().vram_mib) << 20 <= h.texture_budget());
    }
    Ok(())
}

pub const PRESETS: [&str; 6] = ["Low", "Medium", "High", "Ultra", "Overdrive", "Custom"];
pub fn auto(h: Hw) -> usize {
    if h.constrained() || h.logical < 6 || h.physical < 4 {
        0
    } else if !h.hardware_rt || h.dedicated <= 8 << 30 || h.total_ram < 16 << 30 {
        1
    } else if h.dedicated < 16_000_000_000 || h.logical < 12 || h.total_ram < 24 << 30 {
        2
    } else {
        3
    }
}
pub fn overdrive(h: Hw) -> bool {
    h.hardware_rt && h.dedicated >= 12_000_000_000
}
pub fn preset(c: &mut Config, h: Hw, index: usize) -> anyhow::Result<()> {
    let name = PRESETS
        .get(index)
        .ok_or_else(|| anyhow::anyhow!("Unknown preset"))?;
    anyhow::ensure!(
        index != 4 || overdrive(h),
        "Path tracing needs a 12 GB RT adapter for this preset"
    );
    c.set("quality", "preset", name)?;
    if index == 5 {
        return Ok(());
    }
    let rt = index >= 3 && h.hardware_rt;
    let upscale = if index == 0 {
        "native"
    } else if h.dlss {
        "dlss4"
    } else if h.fsr {
        "fsr3"
    } else {
        "native"
    };
    for (key, value) in [
        (
            "Graphics Mode",
            if rt {
                "Ray Traced"
            } else if index == 0 {
                "Classic"
            } else {
                "Enhanced"
            },
        ),
        (
            "Ray Tracing",
            if index == 4 {
                "Path"
            } else if rt {
                "On"
            } else {
                "Off"
            },
        ),
        ("VRAM Budget", "0"),
        ("upscaler", upscale),
        ("profile", if index == 1 { "balanced" } else { "quality" }),
        ("frameGeneration", "off"),
        ("multiplier", "2"),
        ("rayReconstruction", "false"),
        ("denoiser", "auto"),
        (
            "viewingDistance",
            ["400", "800", "1400", "2000", "2400"][index],
        ),
        ("anisotropicFilteringLevel", "16"),
        ("interpolation", "AnisotropicFiltering"),
        ("antiAliasingLevel", "0"),
        ("transparencyMode", "1"),
        (
            "shadowresolution",
            ["Low", "Medium", "High", "High", "Ultra"][index],
        ),
        (
            "shadowdrawdistance",
            ["Near", "Medium", "Far", "VeryFar", "VeryFar"][index],
        ),
        ("shadowstrength", "0.7"),
        ("rtSun", "true"),
        ("rtao", if index == 4 { "medium" } else { "low" }),
        (
            "cutoutLayers",
            if h.local_budget <= 8 << 30 || h.architecture == "RDNA2" {
                "16"
            } else if h.architecture == "RDNA3" {
                "32"
            } else {
                "48"
            },
        ),
        ("giBounces", if index == 4 { "3" } else { "1" }),
        ("spp", "1"),
        ("rtgi", if index == 4 { "multi" } else { "one" }),
        ("reflections", "glossy"),
        ("giDistance", ["100", "200", "300", "500", "1000"][index]),
    ] {
        c.set("quality", key, value)?;
    }
    sanitize(c, h)
}
pub fn visible(h: Hw, k: &str, v: &str) -> bool {
    match k {
        "Graphics Mode" if matches!(v, "Ray Traced" | "Path Traced") => h.hardware_rt,
        "rtSun" | "cutoutLayers" | "rtao" | "rtgi" | "giBounces" | "spp" | "giDistance"
        | "reflections" | "roughness" => h.hardware_rt,
        "denoiser" => h.hardware_rt && (v != "rr" || h.rr),
        "dlssPreset" => h.dlss && v != "cnn",
        "upscaler" if v == "dlss4" => h.dlss,
        "upscaler" if v == "fsr3" => h.fsr,
        "frameGeneration" if v == "fsr3" => h.fsr_fg,
        "profile" | "sharpness" => h.fsr || h.dlss,
        "frameGeneration" if v == "dlss" => h.fg,
        "frameGeneration" | "multiplier" => {
            (h.fg || h.fsr_fg) && (!matches!(v, "3" | "4") || h.mfg)
        }
        "reflex" => h.fg,
        "rrPreset" | "rayReconstruction" => h.rr,
        "Graphics Backend" if v.starts_with("DirectX") => cfg!(windows),
        _ => true,
    }
}
#[test]
fn capability_visibility_and_presets() -> anyhow::Result<()> {
    for name in openbve_rhi::hardware::PROFILES {
        let h = Hw::simulated(name).ok_or_else(|| anyhow::anyhow!("profile"))?;
        for backend in [Backend::Dx11, Backend::Dx12, Backend::Vulkan] {
            let hw = restrict(h, backend);
            for (k, v) in [
                ("Graphics Mode", "Path Traced"),
                ("Graphics Mode", "Ray Traced"),
                ("rtgi", ""),
                ("rtSun", ""),
                ("reflections", ""),
                ("rtao", ""),
            ] {
                assert_eq!(visible(hw, k, v), h.hardware_rt && backend != Backend::Dx11);
            }
            assert_eq!(
                visible(hw, "upscaler", "dlss4"),
                name.starts_with("rtx") && backend == Backend::Dx12
            );
            assert_eq!(visible(hw, "frameGeneration", "dlss"), hw.fg);
            assert_eq!(visible(hw, "upscaler", "fsr3"), backend != Backend::Dx11);
            for v in ["3", "4"] {
                assert_eq!(
                    visible(hw, "multiplier", v),
                    backend == Backend::Dx12 && name.starts_with("rtx50")
                );
            }
            let mut c = Config::default();
            preset(&mut c, hw, auto(hw))?;
            assert!(auto(hw) < 4);
            assert_eq!(preset(&mut c, hw, 4).is_ok(), overdrive(hw));
        }
    }
    Ok(())
}

// The last device used for driving may be a fallback. Never project its
// capabilities onto another API, even for the same adapter ordinal.
type Entry = (Backend, Option<u32>, Hw);
static CHOICES: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
fn cached(key: Backend, adapter: Option<u32>) -> Option<Hw> {
    CHOICES
        .lock()
        .ok()?
        .iter()
        .find(|(b, a, _)| (*b, *a) == (key, adapter))
        .map(|t| t.2)
}
pub fn selected(c: &Config, fallback: Hw) -> Hw {
    let backend = match c.get("display", "Graphics Backend") {
        Some("DirectX 11") => Backend::Dx11,
        Some("Vulkan 1.3") => Backend::Vulkan,
        _ if cfg!(windows) => Backend::Dx12,
        _ => Backend::Vulkan,
    };
    let adapter = c.get("display", "GPU Adapter").and_then(|v| v.parse().ok());
    restrict(cached(backend, adapter).unwrap_or(fallback), backend)
}
pub fn cache_choices(c: &Config, simulated: Option<Hw>) {
    use openbve_rhi::{AdapterPreference, Device};
    let adapter = c.get("display", "GPU Adapter").and_then(|v| v.parse().ok());
    let pref = adapter.map_or(
        AdapterPreference::Hardware,
        AdapterPreference::HardwareIndex,
    );
    let settings = crate::device_settings(c);
    for api in [Backend::Dx12, Backend::Vulkan, Backend::Dx11] {
        if cached(api, adapter).is_some() {
            continue;
        }
        let caps = if let Some(hw) = simulated {
            restrict(hw, api)
        } else {
            let probe = match api {
                Backend::Vulkan => {
                    openbve_rhi::vulkan::VulkanDevice::new_with_settings(pref, false, settings)
                        .map(|d| d.adapter_info())
                }
                #[cfg(windows)]
                Backend::Dx12 => {
                    openbve_rhi::dx12::Dx12Device::new_with_settings(pref, false, settings)
                        .map(|d| d.adapter_info())
                }
                #[cfg(windows)]
                Backend::Dx11 => {
                    openbve_rhi::dx11::Dx11Device::new_with_settings(pref, false, settings)
                        .map(|d| d.adapter_info())
                }
                #[cfg(not(windows))]
                _ => continue,
            };
            match probe {
                Ok(info) => native(info.hardware, api),
                Err(e) => {
                    debug::log(
                        debug::Level::Warn,
                        "rhi",
                        format!("{api:?} adapter {adapter:?} unavailable: {e}"),
                    );
                    Hw::default()
                }
            }
        };
        debug::info(
            "rhi",
            format!(
                "Options {api:?} adapter {adapter:?} RT={} DLSS={} FSR={} FG={}",
                caps.hardware_rt, caps.dlss, caps.fsr, caps.fg
            ),
        );
        if let Ok(mut cache) = CHOICES.lock() {
            cache.push((api, adapter, caps));
        }
    }
}
