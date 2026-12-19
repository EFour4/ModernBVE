//! Regenerate the synthetic trace with fixtures/motor-reference.ps1.
//! The real C# train.dat cases and BVEMotorSound.Update run against a
//! recording host with power maximum 2 and service deceleration 1.5 m/s².
use openbve_formats::train::{TrainDat, parse_train_dat, read_train_dat};
use std::error::Error;

fn compare(dat: TrainDat, trace: &str) -> Result<(), Box<dyn Error>> {
    let rows = [&dat.motor.p1, &dat.motor.p2, &dat.motor.b1, &dat.motor.b2]
        .map(Vec::len)
        .into_iter()
        .max()
        .unwrap_or_default();
    assert_eq!(trace.lines().count(), 3 * (2 * rows + 3));
    for (line, record) in trace.lines().enumerate() {
        let mut fields = record.split_whitespace();
        let speed = fields.next().ok_or("speed")?.parse::<f64>()?;
        let acceleration = fields.next().ok_or("acceleration")?.parse::<f64>()?;
        let max = if acceleration > 0. { 2. } else { 1.5 };
        for actual in openbve_audio::motors(&dat.motor, speed, acceleration, max) {
            let expected = fields.next().ok_or("index")?.parse::<i32>()?;
            let pitch = fields.next().ok_or("pitch")?.parse::<f64>()?;
            let gain = fields.next().ok_or("gain")?.parse::<f64>()?;
            assert_eq!(actual.map_or(-1, |p| p.0), expected, "line {}", line + 1);
            if let Some((_, p)) = actual {
                assert!((p.pitch - pitch).abs() < 1e-6, "pitch line {}", line + 1);
                assert!((p.gain - gain).abs() < 1e-6, "gain line {}", line + 1);
            }
        }
        assert_eq!(fields.next(), None);
    }
    Ok(())
}

#[test]
fn csharp_motor_rows_match_for_power_braking_coast_and_half_steps() -> Result<(), Box<dyn Error>> {
    compare(
        parse_train_dat(include_str!("fixtures/motor.dat"))?,
        include_str!("fixtures/motor.txt"),
    )?;
    if let (Some(train), Some(trace)) = (
        std::env::var_os("MBVE_MOTOR_DAT"),
        std::env::var_os("MBVE_MOTOR_TRACE"),
    ) {
        let trace = std::fs::read_to_string(trace)?;
        compare(read_train_dat(std::path::Path::new(&train), None)?, &trace)?;
        eprintln!(
            "Compared {} additional C# motor states",
            trace.lines().count()
        );
    }
    Ok(())
}
