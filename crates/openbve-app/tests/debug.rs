//! Exercise the actual process console with a redirected input pipe.
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn console_commands_and_logs_outlive_the_initial_frame() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("console test.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_ModernBVE"))
        .args(["--console", "--debug-hold", "--rt", "off", "--log-file"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let input = child.stdin.take().context("stdin")?;
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        let mut input = input;
        writeln!(
            input,
            "jump Harbour\nwhere\njump 150.5\nstep 3\nr.mip_bias -1\nstatus\nquit"
        )
    });
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    writer
        .join()
        .map_err(|_| anyhow::anyhow!("input worker"))??;
    let log = std::fs::read_to_string(path)?;
    let lines = log
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<Result<Vec<_>, _>>()?;
    let has = |text: &str| {
        lines
            .iter()
            .any(|v| v["message"].as_str().is_some_and(|m| m.contains(text)))
    };
    assert!(has("jumped to 180.000"));
    assert!(has("jumped to 150.500"));
    assert!(has("ticks=5 paused"));
    assert!(has("\"r.mip_bias\":-1.0"));
    assert!(String::from_utf8_lossy(&result.stderr).contains("leaving debug hold"));
    Ok(())
}
