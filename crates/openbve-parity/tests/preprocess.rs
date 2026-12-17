//! Plugins/Route.CsvRw/CsvRwRouteParser.{Preprocess,Functions}.cs,
//! Structures/Expression.cs and OpenBveApi/Math/Math.cs.
use openbve_formats::{
    FormatError,
    route::{parse_length, preprocess},
};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/preprocess")
        .join(name)
}

#[test]
fn weighted_include_and_directives_share_the_host_random_stream() -> Result<(), FormatError> {
    let result = preprocess(
        &fixture("main.csv"),
        include_str!("fixtures/preprocess/main.csv"),
        42,
    )?;
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let commands = &result.commands;
    assert_eq!(commands.len(), 4);
    // generate.ps1 runs CsvRwRouteParser.Preprocess.cs against main.csv.
    for (command, row) in commands
        .iter()
        .zip(include_str!("fixtures/preprocess/trace.txt").lines())
    {
        let fields: Vec<_> = row.split('|').collect();
        assert_eq!(fields.len(), 5);
        assert_eq!(command.position.to_string(), fields[0]);
        assert_eq!(command.path.file_name(), Some(fields[1].as_ref()));
        assert_eq!(command.line.to_string(), fields[2]);
        assert_eq!(command.column.to_string(), fields[3]);
        let (name, raw_args) = fields[4]
            .split_once(' ')
            .ok_or_else(|| FormatError::Invalid(row.to_owned()))?;
        assert_eq!(command.name, format!("track{}", name.to_ascii_lowercase()));
        assert_eq!(
            command.args,
            raw_args.split_terminator(';').collect::<Vec<_>>()
        );
    }
    assert_eq!(commands[0].position, 10.);
    assert_eq!(commands[0].args, ["1"]);
    assert_eq!(commands[0].path.file_name(), Some("nested.csv".as_ref()));
    assert_eq!(commands[1].args, ["東京,North", ""]);
    assert_eq!((commands[1].line, commands[1].column), (6, 2));
    assert_eq!(commands[2].args, ["51"]); // Draws three and four of System.Random(42), right to left.
    assert_eq!(commands[3].position, 11.);
    assert_eq!(commands[3].args, ["200", "-20"]);
    Ok(())
}

#[test]
fn rw_sections_comments_and_numeric_keys() -> Result<(), FormatError> {
    let raw = "A route\nsecond line ; description comment\n[Object]\nRail(1)=object.csv\n[Cycle]\n2=1,0,1\n[Signal]\n4=signal.csv,glow.csv\n[Railway]\n50@Curve(400,-45)@Pitch(30); ignore @Turn(1)\n";
    let result = preprocess(&fixture("demo.RW"), raw, 0)?;
    let c = &result.commands;
    assert!(result.is_rw);
    assert_eq!(
        c.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
        [
            "route.comment",
            "structure.rail",
            "cycle.ground",
            "signal",
            "track.curve",
            "track.pitch"
        ]
    );
    assert_eq!(c[0].args, ["A route\nsecond line"]);
    assert_eq!(c[1].indices, [1]);
    assert_eq!(c[2].indices, [2]);
    assert_eq!(c[3].indices, [4]);
    assert_eq!(c[3].args, ["signal.csv", "glow.csv"]);
    assert_eq!(c[4].args, ["400", "-45"]);
    assert_eq!(c[5].position, 50.);
    Ok(())
}

#[test]
fn names_indices_and_load_suffixes() -> Result<(), FormatError> {
    let raw = "Structure.Pole (2; 3).Load(pole.csv),Texture.Background(4).X 6,Structure.Back(1).Aspect 1\nTrain.Timetable(11).Night.Load abc.bmp,Train.Timetable(3).Day bmp.png\nRoute.Signal(5).Set 70,Signal(4).Load a;b,Cycle.Rail(2).Params 3;5,Train.Gauge 1435,Route.RunInterval 120,Train.Flange(1).Set 7";
    let result = preprocess(&fixture("demo.csv"), raw, 0)?;
    let c = &result.commands;
    assert_eq!(
        c.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
        [
            "structure.pole",
            "structure.backgroundx",
            "structure.backgroundaspect",
            "train.timetablenight",
            "train.timetableday",
            "route.signal",
            "signal",
            "cycle.rail",
            "route.gauge",
            "train.interval",
            "train.flange"
        ]
    );
    assert_eq!(c[0].indices, [2, 3]);
    assert_eq!(c[0].args, ["pole.csv"]);
    assert_eq!(c[3].indices, [11]);
    assert_eq!(c[6].args, ["a", "b"]);
    Ok(())
}

#[test]
fn units_apply_before_sort_with_equal_positions_stable() -> Result<(), FormatError> {
    let raw = "With Track,2:3,.Turn 1,5,.Pitch -2,1:0,.Rail 0;;;2,5,.Pitch 4\nOptions.UnitOfLength 100;2,4:1";
    let result = preprocess(&fixture("demo.csv"), raw, 0)?;
    assert_eq!(result.first_position, Some(10.));
    assert_eq!(result.last_position, Some(402.));
    let c = &result.commands;
    assert_eq!(c[0].args, ["-2"]);
    assert_eq!(c[1].args, ["4"]);
    assert_eq!(c[3].args, ["0", "", "", "2"]);
    assert_eq!(c[4].position, 206.);
    assert_eq!(parse_length("2:3", &[1000., 100., 2.]), Some(206.));
    assert_eq!(parse_length("3.5m", &[2.]), Some(7.));
    assert_eq!(parse_length("2:2", &[1.]), None);
    Ok(())
}

#[test]
fn nested_branches_and_inline_sub_indices() -> Result<(), FormatError> {
    let raw = "$Sub(10)=1,$Sub(1)=44,$If($Sub(10)),$If(0),$Sub(1)=99,$Else(),Track.Pitch $Sub($Sub(10)),$EndIf(),$EndIf()";
    let c = preprocess(&fixture("demo.csv"), raw, 0)?;
    assert_eq!(c.commands.len(), 1);
    assert_eq!(c.commands[0].args, ["44"]);
    Ok(())
}

#[test]
fn malformed_control_input_is_bounded_and_diagnosed() {
    for raw in [
        "$Include(loop.csv)",
        "$Include(skipped.csv;0)",
        "$If(1)",
        "$EndIf()",
        "$ChrAscii(128)",
        "$Chr(55296)",
        "$Sub(55)",
        "$If(foo)",
        "$Rnd(2;xx)",
    ] {
        let result = preprocess(&fixture("demo.csv"), raw, 0);
        assert!(
            result.is_err() || result.is_ok_and(|v| !v.warnings.is_empty()),
            "{raw}"
        );
    }
}
