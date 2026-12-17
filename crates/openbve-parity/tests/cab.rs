//! Expectations from Train.OpenBve/{Panel,Sound}, Formats.OpenBve/CFG and
//! TrainManager/SafetySystems/Plugin/Plugin.Functions.cs.
use openbve_formats::{
    cab::*,
    script::{ScriptHost, Variable},
};
use std::f64::consts::PI;

#[test]
fn resolves_cab_configs_with_case_insensitive_bve_paths() -> Test {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cab");
    let panel = read_panel_cfg(&root, None)?;
    assert_eq!(panel.resolution, 640.);
    assert_eq!(panel.elements[0].range, [0., 160.]);
    let bank = read_sound_cfg(&root, None)?;
    assert_eq!(
        bank.file(SoundGroup::BrakeHandle, "releasefast"),
        Some("release.wav")
    );
    assert!(read_ats(&root, None)?.0.ends_with("Dummy.plugin"));
    let files = openbve_formats::vfs::AssetVfs::new(&root)?;
    assert!(resolve_asset(&files, "panel")?.0.ends_with("panel.bmp"));
    Ok(())
}

#[test]
fn panel2_subject_catalog_compiles() -> Test {
    let subjects = "true acc motor kmph mph ms locobrake locobrakenotch locobrakecylinder locobrakepipe bc mr sap bp er door doorl0 doorr0 csc power brake reverser rev hour min sec atc ats31 klaxon horn primaryklaxon primaryhorn secondaryklaxon secondaryhorn doorbuttonl doorbuttonr wiperposition routelimit wheelslip sanders sandlevel";
    for s in subjects.split_whitespace() {
        let p = parse_panel2(&format!(
            "[DigitalNumber]\nDaytimeImage=a.bmp\nInterval=16\nSubject={s}"
        ));
        p.elements[0].program(CabContext::default())?;
    }
    Ok(())
}

#[test]
fn legacy_frame_clips_and_semi_height() {
    let mut p = parse_panel(
        "[SpeedIndicator]\nATC=atc.bmp\nATCRadius=10\nCenter=240,30\n[DigitalIndicator]\nNumber=d.bmp\nSize=10,12",
    );
    let bounds = p.camera_bounds(4.8);
    p.set_background_height(250);
    assert_eq!(bounds, p.camera_bounds(4.8));
    let atc = &p.elements[0];
    assert_eq!(atc.frame_count([100, 10]), 10);
    assert_eq!(atc.frame_clip([100, 10], 2), Some([20, 0, 10, 10]));
    assert_eq!(atc.atc_location(0), Some([240., 40.]));
    let speed = p.project(&p.elements[1], [32., 32.], [0.; 3], 4.8);
    assert_eq!(speed.pivot[1], 0.);
    assert_eq!(
        p.elements[2].frame_clip([30, 127], 9),
        Some([20, 108, 10, 12])
    );
    assert_eq!(p.elements[2].frame_clip([30, 127], 10), None);
}

#[test]
fn csharp_sound_emitter_positions_and_radii() {
    let c = SoundLayout {
        driver: [2., 3., 4.],
        length: 20.,
        axles: [7., -7.],
    };
    let old = bve2_sounds(["Halt.wav"]);
    let bank = parse_sound("[Horn]\nPrimary Loop=x.wav");
    assert_eq!(
        old.positions(SoundGroup::Others, "halt", c),
        [[-2., 3., 3.5]]
    );
    assert_eq!(
        bank.positions(SoundGroup::Others, "halt", c),
        [[2., 3., 5.]]
    );
    assert_eq!(
        bank.positions(SoundGroup::Door, "Open Left", c),
        [[-1.3, 0., 0.]]
    );
    assert_eq!(
        bank.positions(SoundGroup::Switch, "5", c),
        [[0., 0., 7.], [0., 0., -7.]]
    );
    assert_eq!(bank.file(SoundGroup::Horn, "primary"), Some("x.wav"));
    assert_eq!(old.radius(SoundGroup::Horn, "primary"), 5.);
    assert_eq!(bank.radius(SoundGroup::Horn, "primary"), 30.);
    assert_eq!(bank.radius(SoundGroup::Horn, "music"), 10.);
    assert!(!bank.warnings.is_empty());
}
type Test = Result<(), Box<dyn std::error::Error>>;
struct Host;
impl ScriptHost for Host {
    fn query(&mut self, v: Variable, i: Option<i32>) -> f64 {
        match (v, i) {
            (Variable::TrainSpeedometer, None) => -20.,
            (Variable::SafetyPluginState, Some(31)) => 123.,
            (Variable::RightDoorsIndex, Some(1)) => 0.1,
            (Variable::BrakeBrakeCylinder, None) => 98066.5,
            (Variable::TimeSecondsSinceMidnight, None) => 62.5,
            (Variable::Panel2Timetable, None) => 4.,
            _ => 0.,
        }
    }
}
fn run(el: &Element, ctx: CabContext) -> Result<f64, openbve_formats::FormatError> {
    let p = el.program(ctx)?;
    Ok(p.evaluate(&mut Host, &mut el.script_state(), 0.))
}
#[test]
fn panel2_needle_pivot_and_camera_projection() -> Test {
    let p = parse_panel2(
        "[This]\nDaytimeImage=a.bmp\nResolution=500\nCenter=250,200\nOrigin=0,200\n[Needle]\nLocation=250,200\nDaytimeImage=hand.bmp\nOrigin=5,20\nRadius=40\nLayer=3\nSubject=kmph\nMinimum=0\nMaximum=144\nInitialAngle=-90\nLastAngle=90\nNaturalFreq=-4\nDampingRatio=-0.5\nBackstop=1\nColor=#12FE44",
    );
    let e = &p.elements[0];
    assert_eq!(e.color, [18, 254, 68]);
    assert!(e.damping.is_some());
    assert_eq!(e.script_state().minimum, Some(-PI / 2.));
    assert!(run(e, CabContext::default())?.abs() < 1e-12);
    let q = p.project(e, [10., 25.], [0., 0., 1.], 2.);
    assert_eq!(q.pivot, [0., 0., 1.999997]);
    assert_eq!(q.size, [0.08, 0.2]);
    assert_eq!(p.view_angles(2.), [PI / 4., 0.]);
    Ok(())
}
#[test]
fn panel2_subject_suffix_state_and_lamp() -> Test {
    let p = parse_panel2(
        "[DigitalNumber]\nDaytimeImage=a.bmp\nInterval=16\nSubject=ats31d2\n[DigitalNumber]\nDaytimeImage=b.bmp\nInterval=12\nSubject=kmphd2\n[Pilot Lamp]\nDaytimeImage=p.bmp\nSubject=doorR1\n[Timetable]\nWidth=25\nHeight=40",
    );
    let c = CabContext {
        cars: 2,
        ..CabContext::default()
    };
    assert_eq!(
        p.elements
            .iter()
            .map(|e| run(e, c))
            .collect::<Result<Vec<_>, _>>()?,
        [1., 10., 0., 4.]
    );
    assert_eq!(p.elements[0].frame_count([32, 47]), 2);
    assert_eq!(run(&p.elements[2], CabContext::default())?, -1.);
    Ok(())
}
#[test]
fn panel2_led_step_linear_width_and_custom_infix() -> Test {
    let p = parse_panel2(
        "[DigitalGauge]\nSubject=kmph\nStep=10\nMaximum=140\nRadius=24\n[LinearGauge]\nDaytimeImage=bar.bmp\nSubject=kmph\nWidth=8\nMaximum=144\n[Needle]\nDaytimeImage=a.bmp\nFunction=2+3\n[Needle]\nDaytimeImage=b.bmp\nSubject=sec\nSmoothed=true\nInitialAngle=0\nLastAngle=360\nMaximum=60",
    );
    let c = CabContext {
        texture_width: 32,
        ..CabContext::default()
    };
    assert!((run(&p.elements[0], c)? - PI).abs() < 1e-10);
    assert_eq!(run(&p.elements[1], c)?, 0.375);
    assert_eq!(run(&p.elements[2], c)?, 5.);
    assert!((run(&p.elements[3], c)? - PI / 12.).abs() < 1e-10);
    Ok(())
}
#[test]
fn legacy_localized_instruments_and_units() -> Test {
    let p = parse_panel(
        "[Panel]\n背景=運転.bmp\n[View]\nYaw=1\nPitch=0\n[圧力計]\n下針=ブレーキシリンダ:255,12,2\n上針=MR:0,0,0\n単位=kgf/cm^2\n最大=2\n[速度計]\nMaximum=144\n[時計]\n[デジタル速度計]\n数字=d.bmp\nSize=10,12\n[知らせ灯]\n点灯=on.bmp\n消灯=off.bmp\n[ハンドルの段表示]\n画像=br.bmp\n幅=0",
    );
    assert_eq!(p.day.as_deref(), Some("運転.bmp"));
    assert_eq!(p.view_angles(2.), [PI / 4., -0.191986217719376]);
    let c = CabContext::default();
    assert_eq!(p.elements.len(), 11);
    assert_eq!(p.elements[0].color, [255, 12, 2]);
    assert!((run(&p.elements[0], c)? - 2. * PI).abs() < 1e-11);
    assert!((run(&p.elements[2], c)? - 2. * PI).abs() < 1e-11);
    assert_eq!(run(&p.elements[8], c)?, 2.);
    assert_eq!(p.elements[10].frame_count([16, 24]), 16);
    for e in &p.elements {
        e.program(c)?;
    }
    Ok(())
}
#[test]
fn panel_retains_unknown_keys_and_repeated_sections() {
    let p = parse_panel2(
        "[Windscreen]\nDropLife=12\nRestPosition=Right\nFuture=1\n[New]\nX=2\n[DigitalNumber]\nInterval=0",
    );
    assert!(!p.warnings.is_empty());
    assert_eq!(p.blocks[0].values["future"], "1");
    assert_eq!(p.blocks[1].values["x"], "2");
    assert_eq!(p.windscreens[0].drop_life, 12.);
    assert!(p.windscreens[0].rest_right);
}
#[test]
fn sound_cfg_indexed_last_named_first_and_aliases() {
    let s = parse_sound(
        "Version 1.0\n[Motor]\n12=m.wav\n[Run]\n2=a.wav\n2=b.wav ;duplicate\n[Switch]\n5=x.wav\n[Flange]\n7=f.wav\n[Door]\nOpen Left=l.wav\nOpenLeft=q.wav\n[Brake]\nBC Release High=air.wav\n[Plugin]\n3=beep.wav\n[Horn]\nPrimary Release=off.wav\n[Power Handle]\nUp Fast=click.wav\n[Unknown]\nFoo=1",
    );
    assert_eq!(s.file(SoundGroup::Run, "2"), Some("b.wav"));
    assert_eq!(s.file(SoundGroup::Door, "openleft"), Some("l.wav"));
    assert_eq!(s.file(SoundGroup::Horn, "primaryend"), Some("off.wav"));
    assert_eq!(s.file(SoundGroup::Ats, "3"), Some("beep.wav"));
    assert_eq!(s.file(SoundGroup::Ats, "5"), Some("eb.wav"));
    assert_eq!(
        s.file(SoundGroup::MasterController, "upfast"),
        Some("click.wav")
    );
    assert_eq!(s.file(SoundGroup::Brake, "bcreleasehigh"), Some("air.wav"));
    assert_eq!(s.file(SoundGroup::Switch, "5"), Some("x.wav"));
    assert_eq!(s.file(SoundGroup::Flange, "7"), Some("f.wav"));
    assert_eq!(s.file(SoundGroup::Motor, "12"), Some("m.wav"));
    assert!(!s.warnings.is_empty());
}
#[test]
fn bve2_conventional_sounds_prefer_side_specific_files() {
    let s = bve2_sounds([
        "DoorCls.wav",
        "doorclsr.wav",
        "Klaxon.wav",
        "run3.WAV",
        "runX.wav",
        "Motor56.wav",
        "Point.wav",
    ]);
    assert_eq!(s.file(SoundGroup::Door, "closeleft"), Some("DoorCls.wav"));
    assert_eq!(s.file(SoundGroup::Door, "closeright"), Some("doorclsr.wav"));
    assert_eq!(s.file(SoundGroup::Horn, "primary"), Some("Klaxon.wav"));
    assert_eq!(s.file(SoundGroup::Motor, "56"), Some("Motor56.wav"));
    assert_eq!(s.file(SoundGroup::Run, "3"), Some("run3.WAV"));
    assert_eq!(s.file(SoundGroup::Switch, "0"), Some("Point.wav"));
}
#[test]
fn ats_short_path_preserves_semicolons_long_path_skips_docs() {
    assert_eq!(parse_ats("a;\r\nb.dll\n"), "a;b.dll");
    assert_eq!(
        parse_ats(&format!(";{}\r\n  日本.dll ;more", "x".repeat(261))),
        "日本.dll"
    );
}
