//! Checks for the opt-in departure probe only. Compare the states and actual
//! material offsets submitted for this frame with the same tick's ATS response.
//! These fixture-specific mappings never drive the cab.
use super::Engine;
use crate::assets::CabGlyph;
use anyhow::{Context, Result, ensure};

fn rows(draws: &[CabGlyph], prefix: &str, step: f32) -> Result<Vec<i32>> {
    draws
        .iter()
        .filter(|d| d.name.starts_with(prefix))
        .map(|d| {
            let row = d.v / step;
            ensure!(
                (row - row.round()).abs() < 0.001,
                "{} invalid row {row}",
                d.name
            );
            Ok(row.round() as i32)
        })
        .collect()
}

fn number(draws: &[CabGlyph], prefix: &str, expected: i32) -> Result<()> {
    let digits = rows(draws, prefix, 0.1)?;
    let text = digits.iter().map(i32::to_string).collect::<String>();
    ensure!(
        text == expected.to_string(),
        "{prefix} drew {text:?}, expected {expected}"
    );
    Ok(())
}

// exterior/cab/TGMT.animated and TMS.Animated. The driver gauge and the
// stopping target use separate sources even under automatic operation.
fn tgmt(draws: &[CabGlyph], p: &[i32], speed: i32, doors: bool) -> Result<()> {
    number(draws, "speedd_", speed)?;
    let reverse = speed
        .to_string()
        .chars()
        .rev()
        .filter_map(|c| c.to_digit(10))
        .map(|d| d as i32)
        .collect::<Vec<_>>();
    for prefix in ["tmsd3.", "tmsd4."] {
        ensure!(
            rows(draws, prefix, 0.1)? == reverse,
            "{prefix} digits disagree with {speed}"
        );
    }
    for (prefix, slot) in [("tgmtd3_c", 41), ("tgmtd2_t", 42), ("tgmtd2_e", 43)] {
        number(draws, prefix, p[slot])?;
    }
    let has = |name: &str| draws.iter().any(|d| d.name == name);
    for (name, step, expected) in [
        ("sta2.csv", 0.05, p[45]),
        ("point.csv", 0.166667, p[47]),
        ("mode.csv", 0.1, p[62]),
    ] {
        ensure!(
            rows(draws, name, step)? == [expected],
            "{name} expected row {expected}"
        );
    }
    let dock = rows(draws, "dock.csv", 0.5)?;
    let expected = match p[99] {
        0 => vec![],
        2 => vec![1],
        _ => vec![0],
    };
    ensure!(
        dock == expected,
        "dock {dock:?} disagrees with panel[99]={}",
        p[99]
    );
    for (name, on) in [
        ("atomode.csv", p[70] == 0),
        ("d4_noma.csv", p[64] == 1),
        ("speedstandstill.csv", p[88] == 1),
        ("doorl1.csv", p[97] == 1 || doors),
        ("doorr1.csv", p[97] == 1 || doors),
    ] {
        ensure!(has(name) == on, "{name} expected visible={on}");
    }
    eprintln!(
        "TGMT+TMS matched speed={speed} target={} distance={} authority={} station_row={} points_row={} AM_row={} selector={} dock={} doors={doors}",
        p[41], p[42], p[43], p[45], p[47], p[62], p[70], p[99]
    );
    Ok(())
}

// SP1900 EMU ver2022 panel.animated. TIMS uses a 0.08-high strip
// with row ten blank. SelTrac's target/dwell cells are separate meshes,
// submitted right to left, with the unit in slot 36.
fn seltrac(draws: &[CabGlyph], p: &[i32], perceived: f64) -> Result<()> {
    let speed = perceived.abs().floor() as i32;
    let expected = [
        if speed >= 100 { speed / 100 } else { 10 },
        if speed >= 10 { speed / 10 % 10 } else { 10 },
        speed % 10,
    ];
    let digits = rows(draws, "timsspeed", 0.08)?;
    ensure!(digits == expected, "TIMS {digits:?} expected {expected:?}");
    for (prefix, slots, modulus, limit) in [
        ("target_digit", 31..36, 21, 11),
        ("target_unit", 36..37, 10, 3),
        ("tarspd_", 12..15, 11, 10),
    ] {
        let states = draws
            .iter()
            .filter(|d| d.name.starts_with(prefix))
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>();
        let expected = slots
            .rev()
            .map(|i| format!("{prefix}{:02}.csv", (p[i] % modulus).min(limit)))
            .collect::<Vec<_>>();
        ensure!(
            states == expected,
            "{prefix} {states:?} expected {expected:?}"
        );
    }
    for (name, angle) in [
        ("speed.csv", -3.678 + perceived.abs() / 3.6 * 0.0945),
        ("target.csv", -3.678 + f64::from(p[11]) / 5.16 * 0.14),
    ] {
        let needle = draws
            .iter()
            .find(|d| d.name == name)
            .with_context(|| format!("missing {name}"))?;
        ensure!(
            (needle.angle_x - angle).abs() < 1e-6,
            "{name} {} expected {angle}",
            needle.angle_x
        );
    }
    for (name, on) in [
        ("autoon.csv", p[70] == 0),
        ("docked.csv", p[21] != 0),
        ("psdclosed.csv", p[22] != 0),
    ] {
        ensure!(
            draws.iter().any(|d| d.name == name) == on,
            "{name} expected visible={on}"
        );
    }
    eprintln!(
        "SelTrac+TIMS matched speed={speed} target={} target/dwell={:?} unit={} target_digits={:?} selector={} dock={} PSD={}",
        p[11],
        &p[31..36],
        p[36],
        &p[12..15],
        p[70],
        p[21],
        p[22]
    );
    Ok(())
}

impl Engine<'_> {
    pub(super) fn audit_hmi(&self, label: &str) -> Result<()> {
        let train = self.train()?;
        let plugin = self.plugin.as_ref().context("missing plugin")?;
        let p = &plugin.panel;
        ensure!(p.len() >= 256, "truncated panel");
        let car = train
            .cars()
            .get(train.specification().cab.car.0)
            .context("driver")?;
        let perceived = car.perceived_speed * 3.6;
        let speed = perceived.abs().floor() as i32;
        let draws = self.display.cab_draws();
        let entries = p
            .iter()
            .take(256)
            .enumerate()
            .filter(|(_, v)| **v != 0)
            .map(|(i, v)| format!("{i}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!(
            "HMI {label} tick={} time={:.3} plugin={} calls={} train_kph={:.3} perceived_kph={perceived:.3} handles={:?} panel[0..256] (omitted slots zero) {entries}",
            self.world.ticks(),
            self.world.time(),
            plugin.name(),
            plugin.calls,
            train.speed() * 3.6,
            self.actual
        );
        if plugin.name().eq_ignore_ascii_case("TGMTNetBridge.dll") {
            tgmt(
                draws,
                p,
                speed,
                train.doors.fraction().iter().any(|v| *v > 0.),
            )?;
        } else if draws.iter().any(|d| d.name.starts_with("timsspeed")) {
            seltrac(draws, p, perceived)?;
        }
        Ok(())
    }
}

#[test]
fn rejects_stale_cab_digits_and_wrong_texture_rows() -> Result<()> {
    let mut draws = [
        CabGlyph {
            angle_x: 0.,
            name: "speedd_2_0.csv".into(),
            v: 0.1,
        },
        CabGlyph {
            angle_x: 0.,
            name: "speedd_2_1.csv".into(),
            v: 0.8,
        },
    ];
    number(&draws, "speedd_", 18)?;
    assert!(number(&draws, "speedd_", 0).is_err());
    draws[1].v = 0.75;
    assert!(number(&draws, "speedd_", 18).is_err());
    Ok(())
}
