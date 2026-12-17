use super::*;
use crate::{
    animated::{AnimatedSection, parse_animated},
    route::parse_route,
    script::{ScriptHost, Variable},
};
use std::path::PathBuf;

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../reference/OpenBVE-master/assets")
}

struct Host;
#[test]
fn code_pages_are_indexed_by_path_and_preserve_unknown_rows() -> Result<()> {
    use crate::encoding::TextEncoding;
    let mut config = Options::parse(
        "[routeEncodings]\r\n950 = R 1.csv\r\n950 = R=2.csv\r\n777 = unknown.csv\r\n[trainEncodings]\r\n932 = R 1.csv\r\n",
    );
    let r = Path::new("R 1.csv");
    assert_eq!(config.encoding_for(false, r), Some(TextEncoding::Big5));
    assert_eq!(config.encoding_for(true, r), Some(TextEncoding::ShiftJis));
    config.set_encoding(false, r, Some(TextEncoding::Utf8))?;
    assert_eq!(config.encoding_for(false, r), Some(TextEncoding::Utf8));
    config.set_encoding(false, r, None)?;
    assert_eq!(config.encoding_for(false, r), None);
    assert_eq!(
        config.encoding_for(false, Path::new("R=2.csv")),
        Some(TextEncoding::Big5)
    );
    assert!(config.as_str().contains("777 = unknown.csv\r\n"));
    Ok(())
}
impl ScriptHost for Host {
    fn query(&mut self, _: Variable, _: Option<i32>) -> f64 {
        1.
    }
}

#[test]
fn translation_uses_the_reference_damping_response() -> Result<()> {
    let doc = parse_animated(
        "[Object]\nStates=RB.csv\nTranslateXFunction=2\nTranslateXDamping=2,1\nTranslateYFunction=if[pluginstate[78]==1,-0.014,0]\nTranslateYDamping=30,0.9\nRotateYFunction=-0.014\nRotateYDamping=30,0.9\nTranslateZFunction=-0.004\nTranslateZDamping=40,0.9",
        Path::new("panel.animated"),
    )?;
    assert!(doc.warnings.is_empty());
    let AnimatedSection::Object(object) = &doc.sections[0] else {
        return Err(FormatError::Invalid("object missing".into()));
    };
    let mut instance = object.instance();
    let mut host = Host;
    let mut tick = |dt, enabled| {
        instance
            .update(&mut host, dt, true, enabled)?
            .ok_or_else(|| FormatError::Invalid("missing frame".into()))
    };
    assert_eq!(tick(0.6, true)?.translation, glam::DVec3::ZERO);
    let f = tick(0.01, true)?;
    // Critically damped step, C# Damping.Update carries the remainder 0.1 s.
    assert!((f.translation.x - 2. * (1. - 1.2 * (-0.2_f64).exp())).abs() < 1e-12);
    assert_eq!(f.translation.y, f.angles.y);
    assert_eq!(
        tick(0., false)?.translation,
        glam::DVec3::new(2., -0.014, -0.004)
    );
    assert!(
        parse_animated(
            "[Object]\nStates=a\nTranslateYDamping=0,1",
            Path::new("bad.animated")
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn official_language_packs_and_escapes() -> Result<()> {
    for file in
        std::fs::read_dir(assets().join("Languages")).map_err(|e| FormatError::io(assets(), e))?
    {
        let path = file.map_err(|e| FormatError::io(assets(), e))?.path();
        if path.extension().is_some_and(|e| e == "xlf") {
            let lang = Language::read(&path)?;
            assert!(!lang.name.is_empty(), "{}", path.display());
            assert!(
                lang.get("openbve.start.title").is_some(),
                "{}",
                path.display()
            );
            if lang.code == "zh-HK" {
                assert_eq!(lang.get("start.title"), Some("開始新遊戲"));
            }
        }
    }
    let us = Language::read(&assets().join("Languages/en-US.xlf"))?;
    assert!(
        us.get("about.description")
            .is_some_and(|d| d.contains("\r\n\r\n"))
    );
    Ok(())
}

#[test]
fn options_keep_unrelated_lines_and_all_classic_sections() -> Result<()> {
    let text = "\u{feff}; heading\r\n[interface]\r\nfolder=Default\r\n[display]\r\nwindowWidth  = 960   ; note\r\n[quality]\r\nviewingDistance = 600\r\n[objectOptimization]\r\nbasicThreshold = 1500\r\n[simulation]\r\ntoppling = true\r\n[sound]\r\nnumber=16\r\n[verbosity]\r\ndebugLog=false\r\n[unknown]\r\npath=abc=123";
    let mut options = Options::parse(text);
    assert_eq!(options.as_str(), text);
    assert_eq!(
        options.get("Object Optimization", "Basic Threshold"),
        Some("1500")
    );
    options.set("display", "windowwidth", "1280")?;
    assert_eq!(options.as_str(), text.replace("960", "1280"));
    let graphics = GraphicsOptions {
        backend: "DirectX 12".into(),
        adapter: "RTX 5070 Ti".into(),
        ray_tracing: "On".into(),
        vram_mib: 8192,
    };
    options.set_graphics(&graphics)?;
    assert_eq!(Options::parse(options.as_str()).graphics(), graphics);
    assert_eq!(options.get("unknown", "path"), Some("abc=123"));
    options.remember("recentlyUsedRoutes", Path::new("a.csv"))?;
    options.remember("recentlyUsedRoutes", Path::new("b.csv"))?;
    options.remember("recentlyUsedRoutes", Path::new("a.csv"))?;
    assert_eq!(
        options.recent("recentlyUsedRoutes"),
        [PathBuf::from("a.csv"), PathBuf::from("b.csv")]
    );
    assert!(options.set("display", "bad", "key\n[section]").is_err());
    Ok(())
}

#[test]
fn official_controls_and_joystick_export() -> Result<()> {
    let config = Controls::read(&assets().join("Controls/Default.controls"))?;
    for command in [
        "POWER_INCREASE",
        "SINGLE_BRAKE",
        "REVERSER_FORWARD",
        "DOORS_LEFT",
        "HORN_PRIMARY",
        "CAMERA_INTERIOR",
        "TIMETABLE_TOGGLE",
    ] {
        assert!(
            config.bindings.iter().any(|b| b.command == command),
            "{command}"
        );
    }
    let safety: Vec<_> = config
        .bindings
        .iter()
        .filter_map(|b| b.command.strip_prefix("SECURITY_"))
        .collect();
    assert_eq!(
        safety,
        [
            "S", "A1", "A2", "B1", "B2", "C1", "C2", "D", "E", "F", "G", "H", "I", "J", "K", "L"
        ]
    );
    assert_eq!(Controls::parse(&config.export())?, config);
    let extra = Controls::parse(
        "POWER_FULLAXIS, joystick, 0, axis, 2, -1, 6\nTIMETABLE_TOGGLE, joystick, 1, button, 2, 7\nCAMERA_INTERIOR, joystick, 0, hat, 2, 4, 1",
    )?;
    assert_eq!(extra.bindings[1].option, 7);
    assert_eq!(Controls::parse(&extra.export())?, extra);
    Ok(())
}

#[test]
fn official_and_custom_hud_elements() -> Result<()> {
    let hud = read_hud(&assets().join("In-game/Default/interface.cfg"))?;
    assert_eq!(hud[0].subject, "messages");
    assert_eq!(hud[0].position, [8., 18.]);
    assert_eq!(hud[0].transition, 3);
    assert_eq!(hud.last().map(|e| e.value), Some([0., 15.]));
    for subject in [
        "power",
        "brake",
        "single",
        "clock",
        "stoplefttick",
        "stoprighttick",
        "stopnonetick",
        "ats",
    ] {
        assert!(hud.iter().any(|e| e.subject == subject));
    }
    let custom = parse_hud(
        "[element]\nsubject=ATS255\nposition=3.5,-2\nalignment=2,-3\ntextcolor=#abcdef11\n[element]\nsubject=ats0",
    )?;
    assert_eq!(custom[0].ats, Some(255));
    assert_eq!(custom[0].alignment, [1, -1]);
    assert_eq!(custom[0].text_color, [0xab, 0xcd, 0xef, 255]);
    assert_eq!(custom[1].ats, Some(0));
    Ok(())
}

#[test]
fn route_map_and_gradient_match_reference_padding() -> Result<()> {
    let route = parse_route(
        Path::new("test.csv"),
        "With Track\n0,.Sta Alpha,.Pitch 10\n100,.Sta Beta\n125,.Curve 400\n400,.Pitch 0",
        1,
    )?;
    let data = Illustrations::new(&route, 216, 132)?;
    assert_eq!(data.map.len(), 13);
    assert_eq!(data.gradient[0], [8., 108.]);
    assert_eq!(data.gradient[12], [208., 58.]);
    assert_eq!(data.stations[1].name, "Beta");
    assert_eq!(data.stations[1].map, data.map[4]);
    assert_eq!(data.radii[5], 400.);
    assert_eq!(data.permille[0], 10.);
    assert!(Illustrations::new(&route, 16, 16).is_err());
    Ok(())
}
