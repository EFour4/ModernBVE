//! Set MBVE_TML_ROUTE/TRAIN and MBVE_EAL_ROUTE/TRAIN to exercise local content.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use std::{
    env,
    io::Write,
    process::{Command, Stdio},
};
#[test]
fn first_destination_frame() -> Result<()> {
    for (route, dest) in [("DEMO", "Harbour"), ("TML", "TWW"), ("EAL", "FAN")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ModernBVE"));
        if route != "DEMO" {
            let Some(path) = env::var_os(format!("MBVE_{route}_ROUTE")) else {
                continue;
            };
            let train = env::var(format!("MBVE_{route}_TRAIN"))?;
            cmd.arg(format!("/route={}", path.to_string_lossy()))
                .arg(format!("/train={train}"));
        }
        let tmp = tempfile::tempdir()?;
        let png = tmp.path().join("destination.png");
        let mut child = cmd
            .args([
                "--console",
                "--debug-hold",
                "--no-plugins",
                "--rt",
                "off",
                "--start-position",
                "0",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        writeln!(
            child.stdin.take().context("console")?,
            "timetable\njump_frame {dest} {}\nquit",
            png.display()
        )?;
        let result = child.wait_with_output()?;
        let text = String::from_utf8_lossy(&result.stderr);
        let record = text
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|v| serde_json::from_str::<serde_json::Value>(v["message"].as_str()?).ok())
            .find(|v| v["first_frame_depth_m"].as_f64().is_some_and(|z| z > 0.));
        ensure!(
            result.status.success()
                && record.is_some_and(
                    |v| v["timetable"] == true && v["draws"].as_u64().is_some_and(|n| n > 0)
                )
                && png.is_file(),
            "{route} {text}"
        );
    }
    Ok(())
}
