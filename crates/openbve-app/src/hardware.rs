//! Startup limits use the active adapter, never the marketing tier alone.
use crate::{Config, cli::Backend, debug, ui};
use openbve_rhi::HardwareCapabilities as Hw;
use std::sync::Mutex;
static ACTIVE: Mutex<Option<Hw>> = Mutex::new(None);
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
    hw.fsr = backend == Backend::Dx12 && sdk.fsr;
    hw
}
pub fn restrict(mut hw: Hw, backend: Backend) -> Hw {
    if backend == Backend::Dx11 {
        hw.hardware_rt = false;
        hw.fsr = false;
    }
    if backend != Backend::Dx12 {
        hw.dlss = false;
        hw.rr = false;
        hw.fg = false;
        hw.mfg = false;
    }
    hw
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
    if !h.rr || !dlss || !h.hardware_rt {
        if get("rayReconstruction") == "true" {
            change("rayReconstruction", "false")?;
        }
        if get("denoiser") == "rr" {
            change("denoiser", "auto")?;
        }
    }
    if matches!(get("frameGeneration"),"dlss" if !h.fg)
        || matches!(get("frameGeneration"),"fsr3" if !h.fsr)
    {
        change("frameGeneration", "off")?;
    }
    if (!h.mfg || get("frameGeneration") != "dlss") && matches!(get("multiplier"), "3" | "4") {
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
        assert!(h.pool() <= h.dedicated * 55 / 100);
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
