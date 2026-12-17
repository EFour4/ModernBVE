//! C# arithmetic and spring traces from fixtures/script/generate.ps1.
//! Edge cases adapted from Studio's bve-formats/tests/function.rs.
#![forbid(unsafe_code)]

use openbve_formats::script::{Damping, FunctionScriptProgram, ScriptHost, ScriptState, Variable};
use std::{error::Error, path::Path};

struct Inputs;

impl ScriptHost for Inputs {
    fn query(&mut self, variable: Variable, index: Option<i32>) -> f64 {
        match (variable, index) {
            (Variable::SafetyPluginState, Some(i @ 0..=15)) => f64::from(i * 3),
            (Variable::LeftDoors, None) => 0.25,
            (Variable::RightDoorsIndex, Some(-1)) => 0.5,
            (Variable::TrainSpeed, None) => 4.,
            (Variable::TrainSpeedometer, None) => 5.,
            (Variable::CurveRadius, None) => 6.,
            (Variable::CurveCant, None) => 7.,
            (Variable::SectionAspectNumber, None) => 8.,
            _ => 0.,
        }
    }
}
type Test = Result<(), Box<dyn Error>>;
#[test]
fn reference_scripts_and_damping() -> Test {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/script/traces.txt");
    let text = std::fs::read_to_string(file)?;
    let mut n = 0;
    for line in text.lines() {
        let (source, expected) = line.split_once('\t').ok_or("invalid fixture")?;
        let mut state = ScriptState::default();
        let mut response = if let Some(ratio) = source.strip_prefix("spring:") {
            Some(Damping::new(5., ratio.parse()?)?)
        } else {
            None
        };
        let program = if let Some(rpn) = source.strip_prefix("rpn:") {
            Some(FunctionScriptProgram::rpn(rpn)?)
        } else if response.is_none() {
            Some(FunctionScriptProgram::infix(source)?)
        } else {
            None
        };
        for (i, value) in expected.split_whitespace().enumerate() {
            let actual = if let Some(spring) = &mut response {
                spring.update(0.125, if i < 7 { 1. } else { -0.5 }, true)
            } else {
                program
                    .as_ref()
                    .ok_or("missing program")?
                    .evaluate(&mut Inputs, &mut state, 0.125)
            };
            let golden = value.parse::<f64>()?;
            assert!(
                (actual - golden).abs() < 1e-12,
                "{source}, step {i}: {actual} vs {golden}"
            );
            n += 1;
        }
    }
    assert_eq!(n, 384);
    Ok(())
}
#[test]
fn query_catalogue_matches_reference_compiler() -> Test {
    struct Recorder(Option<(Variable, Option<i32>)>);
    impl ScriptHost for Recorder {
        fn query(&mut self, v: Variable, i: Option<i32>) -> f64 {
            self.0 = Some((v, i));
            1.
        }
    }
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/script/queries.txt");
    let text = std::fs::read_to_string(file)?;
    assert_eq!(text.lines().count(), 172);
    for line in text.lines().chain([
        "rearCoupler\tRearCoupler",
        "2 rearCouplerIndex\tRearCouplerIndex",
        "locoBrakeNotches\tLocoBrakeNotches",
    ]) {
        let (source, name) = line.split_once('\t').ok_or("missing instruction name")?;
        let mut host = Recorder(None);
        let program = FunctionScriptProgram::rpn(source)?;
        assert_eq!(
            program.evaluate(&mut host, &mut ScriptState::default(), 0.),
            1.
        );
        let (v, i) = host.0.ok_or("missing host call")?;
        assert_eq!(format!("{v:?}"), name, "{source}");
        assert_eq!(i, source.starts_with("2 ").then_some(2));
    }
    Ok(())
}
#[test]
fn result_pinning_and_random_modes() -> Test {
    let draws = FunctionScriptProgram::infix("RandomInt[0,2147483647]")?;
    let mut extreme = ScriptState::seeded(i32::MIN);
    for n in [
        1559595546.,
        1755192844.,
        1649316172.,
        1198642031.,
        442452829.,
    ] {
        assert_eq!(draws.evaluate(&mut Inputs, &mut extreme, 0.), n);
    }
    let p = FunctionScriptProgram::infix("value+1")?;
    let mut state = ScriptState::default();
    state.maximum = Some(0.5);
    assert_eq!(p.evaluate(&mut Inputs, &mut state, 0.), 0.5);
    assert_eq!(p.evaluate(&mut Inputs, &mut state, 0.), 0.5);
    assert_eq!(state.last_result, 2.);
    let p = FunctionScriptProgram::infix("RandomInt[3,10,1]")?;
    let mut state = ScriptState::seeded(22);
    let n = p.evaluate(&mut Inputs, &mut state, 0.);
    assert!((3. ..10.).contains(&n) && n.fract() == 0.);
    assert_eq!(p.evaluate(&mut Inputs, &mut state, 0.), n);
    let p = FunctionScriptProgram::infix("Random[-1,1]")?;
    let mut a = ScriptState::seeded(3);
    let mut b = ScriptState::seeded(3);
    for _ in 0..16 {
        let n = p.evaluate(&mut Inputs, &mut a, 0.);
        assert!((-1. ..1.).contains(&n));
        assert_eq!(n, p.evaluate(&mut Inputs, &mut b, 0.));
    }
    Ok(())
}
#[test]
fn binary_plus_evaluates_a_trailing_product_first() -> Test {
    // FunctionScript.Notation.cs emits the right-hand product first only for
    // two arguments. The order is observable when both operands draw numbers.
    for (source, postfix) in [
        (
            "50 - Plus[RandomInt[0,100],Times[RandomInt[0,10],2]]",
            "50 0 10 randomint 2 * 0 100 randomint + -",
        ),
        (
            "50 - (RandomInt[0,100] + RandomInt[0,10]*2)",
            "50 0 10 randomint 2 * 0 100 randomint + -",
        ),
        (
            "Plus[RandomInt[0,100],Times[RandomInt[0,10],2],5]",
            "0 100 randomint 0 10 randomint 2 * + 5 +",
        ),
    ] {
        let program = FunctionScriptProgram::infix(source)?;
        let reference = FunctionScriptProgram::rpn(postfix)?;
        let mut actual = ScriptState::seeded(22);
        let mut expected = ScriptState::seeded(22);
        for _ in 0..8 {
            assert_eq!(
                program.evaluate(&mut Inputs, &mut actual, 0.),
                reference.evaluate(&mut Inputs, &mut expected, 0.),
                "{source}"
            );
        }
    }
    Ok(())
}
#[test]
fn rpn_stack_and_host_queries() -> Test {
    let mut state = ScriptState::default();
    for i in 0..=15 {
        for p in [
            FunctionScriptProgram::infix(&format!("PluginState[{i}]"))?,
            FunctionScriptProgram::rpn(&format!("{i} ats"))?,
        ] {
            assert_eq!(p.evaluate(&mut Inputs, &mut state, 0.), f64::from(i * 3));
        }
    }
    for (s, v) in [
        ("leftdoors + rightdoors[-1]", 0.75),
        ("if[speed > 2, if[speedometer==5, radius, 0], -1]", 6.),
        ("sectionaspectnumber+cant", 15.),
        ("pluginstate[2.5]", 6.),
        ("atan2[1,1]+asin[0]+acos[1]", std::f64::consts::FRAC_PI_4),
        ("ln[exp[1]]+ceil[2.1]+atan[0]", 4.),
    ] {
        assert_eq!(
            FunctionScriptProgram::infix(s)?.evaluate(&mut Inputs, &mut state, 0.),
            v
        );
    }
    assert_eq!(
        FunctionScriptProgram::rpn("2 ~ * 7 <> -")?.evaluate(&mut Inputs, &mut state, 0.),
        3.
    );
    Ok(())
}
#[test]
fn invalid_scripts_are_errors() {
    for s in ["", "1 +", "1 2", "unknown", "~", "1 ?"] {
        assert!(FunctionScriptProgram::rpn(s).is_err(), "{s}");
    }
    for s in [
        "1.2.3", "if[1,2]", "unknown", "time +", "(1", "sin[]", "plus[3,]",
    ] {
        assert!(FunctionScriptProgram::infix(s).is_err(), "{s}");
    }
    assert!(FunctionScriptProgram::infix(&"(".repeat(100000)).is_err());
}
