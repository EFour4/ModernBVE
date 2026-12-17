//! Animated object section fixtures adapted from Studio bve-formats/tests/animated.rs.
//! Expected defaults and state indexing follow Plugins/Object.Animated/Plugin.Parser.cs
//! and Plugins/Formats.OpenBve/Block.cs. UV samples use the floor-based wrap
//! in OpenBveApi/Objects/ObjectTypes/AnimatedObject/AnimatedObject.cs.
#![forbid(unsafe_code)]
use glam::{DVec2, DVec3};
use openbve_formats::{
    animated::{AnimatedSection, TextureOverride, parse_animated},
    script::{ScriptHost, ScriptState, Variable},
};
use openbve_math::TrackDistance;
use std::{error::Error, path::Path};
type Test = Result<(), Box<dyn Error>>;
struct Host;
impl ScriptHost for Host {
    fn query(&mut self, v: Variable, _: Option<i32>) -> f64 {
        match v {
            Variable::LeftDoors => 0.75,
            Variable::RightDoors => 0.25,
            Variable::TimetableVisible => 1.,
            _ => 0.,
        }
    }
}

// A point train at the track origin makes the C# trackdistance instruction
// return exactly the follower coordinate supplied to ExecuteScript.
struct TrackHost;
impl ScriptHost for TrackHost {
    fn query(&mut self, _: Variable, _: Option<i32>) -> f64 {
        0.
    }
    fn query_at_track(&mut self, variable: Variable, _: Option<i32>, at: TrackDistance) -> f64 {
        assert_eq!(variable, Variable::TrainTrackDistance);
        at.0
    }
}

#[test]
fn track_followers_move_before_state_and_translation() -> Test {
    // AnimatedObject.CreateObject initializes state zero and both axles.
    // TrackFollowingObject.Update moves them only if already visible.
    let doc = parse_animated(
        "[Object]\nStates=a,b\nAxles=3,-2\nTrackFollowerFunction=value+currentstate+delta+trackdistance\nStateFunction=1-currentstate\nTranslateXFunction=trackdistance\nRefreshRate=0.25",
        Path::new("moving.animated"),
    )?;
    let [AnimatedSection::Object(object)] = doc.sections.as_slice() else {
        return Err("missing object".into());
    };
    let mut actor = object.instance_at(TrackDistance(10.));
    for (state, front, rear) in [(1, 13., 8.), (0, 24.5, 19.5), (1, 35., 30.)] {
        let frame = actor
            .update(&mut TrackHost, 0.5, true, true)?
            .ok_or("sample")?;
        assert_eq!(frame.state, state);
        assert_eq!(frame.translation.x, front);
        let axles = frame.axles.ok_or("missing followers")?;
        assert_eq!(axles.front, TrackDistance(front));
        assert_eq!(axles.rear, TrackDistance(rear));
    }
    Ok(())
}

#[test]
fn sound_follower_uses_relative_updates_and_independent_channel_history() -> Test {
    // WorldSound.Update skips long ticks, then calls UpdateRelative with
    // the placement plus the script result before executing volume and pitch.
    let doc = parse_animated(
        "[Sound]\nFileName=fan.wav\nTrackFollowerFunction=value+1\nVolumeFunction=trackdistance+value\nPitchFunction=value+2\n[Sound]\nFileName=horn.wav\nVolume=0.75",
        Path::new("sound.animated"),
    )?;
    let [AnimatedSection::Sound(fan), AnimatedSection::Sound(horn)] = doc.sections.as_slice()
    else {
        return Err("missing sounds".into());
    };
    let mut sound = fan.instance_at(TrackDistance(10.));
    assert!(sound.update(&mut TrackHost, 0.051).is_none());
    for (position, volume, pitch) in [(21., 21., 2.), (33., 54., 4.)] {
        let frame = sound.update(&mut TrackHost, 0.05).ok_or("sound update")?;
        assert_eq!(frame.track_position, TrackDistance(position));
        assert_eq!((frame.volume, frame.pitch), (volume, pitch));
    }
    let fixed = horn
        .instance_at(TrackDistance(3.))
        .update(&mut TrackHost, 0.01)
        .ok_or("fixed")?;
    assert_eq!(fixed.track_position, TrackDistance(3.));
    assert_eq!((fixed.volume, fixed.pitch), (0.75, 1.));
    Ok(())
}

#[test]
fn includes_state_slots_damping_and_directional_uv() -> Test {
    let src = r#"[Include]
Position=1,2,3
日本語\signal.csv
灯.animated
[Object]
Position = —1, 2, 4
States = off.csv, ,null,on.b3d ; slots cannot be collapsed
StateFunctionRPN = leftdoors rightdoors > 3 0 ?
TranslateXDirection=0,0,-1
TranslateXFunction=value+delta
RotateZDirection=0,1,0
RotateZFunction=1
RotateZDamping=5,0.4
TextureShiftXDirection=0.5,1
TextureShiftXFunction=-0.25
TextureShiftYFunctionRPN=1.25
ScaleYFunction=2
TrackFollowerFunction = 6
Axles=4,-4
RefreshRate=0.25
"#;
    let doc = parse_animated(src, Path::new("test.animated"))?;
    assert!(doc.warnings.is_empty(), "{:?}", doc.warnings);
    let [
        AnimatedSection::Include(include),
        AnimatedSection::Object(object),
    ] = doc.sections.as_slice()
    else {
        return Err("blocks".into());
    };
    assert_eq!(include.position, DVec3::new(1., 2., 3.));
    assert_eq!(include.files, [r"日本語\signal.csv", "灯.animated"]);
    assert_eq!(
        object.states,
        [Some("off.csv".into()), None, None, Some("on.b3d".into())]
    );
    assert_eq!(object.position, DVec3::new(-1., 2., 4.));
    assert_eq!(object.rotation_axes[2], DVec3::Y);
    assert_eq!(object.axles, DVec2::new(4., -4.));
    assert_eq!(object.texture_repeat(), [true, true]);
    assert_eq!(object.texture_override, TextureOverride::None);
    let mut actor = object.instance();
    let sample = actor
        .update(&mut Host, 0.125, true, true)?
        .ok_or("first update")?;
    assert_eq!(sample.state, 3);
    assert_eq!(sample.translation, DVec3::new(-1., 2., 3.875));
    assert_eq!(sample.angles, DVec3::ZERO);
    assert_eq!(sample.scale, DVec3::new(1., 2., 1.));
    assert_eq!(sample.uv_shift, DVec2::new(0.375, 1.));
    assert!(actor.update(&mut Host, 0.25, false, true)?.is_none());
    let sample = actor
        .update(&mut Host, 0.125, false, true)?
        .ok_or("second update")?;
    assert_eq!(sample.translation.z, 3.5);
    Ok(())
}
#[test]
fn timetable_overrides_compiled_state_and_hidden_state_skips_channels() -> Test {
    let doc = parse_animated(
        "[Object]\rStates=a,b\rStateFunction=0\rTextureOverride=Timetable\r[Object]\rStates=x\rStateFunction=totalstates\rTranslateXFunction=2",
        Path::new("test.animated"),
    )?;
    let [AnimatedSection::Object(a), AnimatedSection::Object(b)] = doc.sections.as_slice() else {
        return Err("objects".into());
    };
    assert_eq!(
        a.instance()
            .update(&mut Host, 0., true, true)?
            .ok_or("timetable")?
            .state,
        1
    );
    let frame = b
        .instance()
        .update(&mut Host, 0., true, true)?
        .ok_or("hidden")?;
    assert_eq!(frame.state, -1);
    assert_eq!(frame.translation, DVec3::ZERO);
    Ok(())
}
#[test]
fn sound_and_state_change_have_distinct_file_and_script_rules() -> Test {
    let src = "[Object]\nStates=a,b,c\n[Sound]\nFileName=fan.wav\nPitch=1 + leftdoors\nVolume=0.5\nVolumeFunction=rightdoors\n[State Change Sound]\nFileNames=a.wav,,c.wav\nPosition=1,2,3\nPlayOnHide=false";
    let doc = parse_animated(src, Path::new("sound.animated"))?;
    let [
        _,
        AnimatedSection::Sound(sound),
        AnimatedSection::StateChangeSound(change),
    ] = doc.sections.as_slice()
    else {
        return Err("sounds".into());
    };
    assert_eq!(sound.files, [Some("fan.wav".into())]);
    assert_eq!(sound.radius, 30.);
    assert_eq!(sound.volume, 0.5);
    assert_eq!(
        sound.pitch_function.as_ref().ok_or("pitch")?.evaluate(
            &mut Host,
            &mut ScriptState::default(),
            0.
        ),
        1.75
    );
    assert_eq!(change.object_section, Some(0));
    assert_eq!(change.file_for_transition(-1, 2), Some("c.wav"));
    assert_eq!(change.file_for_transition(0, 1), None);
    assert_eq!(change.file_for_transition(1, -1), None);
    assert_eq!(change.play_on_hide, Some(false));
    Ok(())
}
#[test]
fn unexpected_directives_and_external_scripts_are_reported() -> Test {
    let doc = parse_animated(
        "[Object]\nStates=a\nStates=b\nTranslateXScript=custom.cs?a=2\nUnknown=abc\nAxles=1,2\n[Other]\nRaw Data",
        Path::new("x.animated"),
    )?;
    assert!(doc.warnings.len() >= 5);
    assert!(
        doc.warnings
            .iter()
            .any(|w| w.line == 5 && w.message.contains("unknown"))
    );
    let AnimatedSection::Object(obj) = &doc.sections[0] else {
        return Err("missing object".into());
    };
    assert_eq!(obj.states, [Some("a".into())]);
    assert_eq!(obj.axles, DVec2::new(0.5, -0.5));
    assert!(obj.instance().update(&mut Host, 0.1, true, true).is_err());
    assert!(parse_animated("[Object]\nStates=a\nStateFunction=bogus", Path::new("x")).is_err());
    Ok(())
}
