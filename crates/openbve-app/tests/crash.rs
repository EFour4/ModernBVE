#![forbid(unsafe_code)]
use anyhow::{Context, Result};
use std::{fs, process::Command};
#[test]
fn noninteractive_fatal_reports() -> Result<()> {
    for (kind, code, raw) in [
        ("panic", "SYS-9001", "Rust failure"),
        ("rhi", "RHI-1001", "0x887A0006"),
        ("ats", "ATS-4001", "1114"),
    ] {
        let tmp = tempfile::tempdir()?;
        let exe = tmp
            .path()
            .join(format!("fault{}", std::env::consts::EXE_SUFFIX));
        fs::copy(env!("CARGO_BIN_EXE_ModernBVE"), &exe)?;
        let logs = tmp.path().join("logs");
        fs::create_dir(&logs)?;
        fs::write(
            logs.join("latest.log"),
            "{\"message\":\"C:\\\\Users\\\\privatePilot\\\\test\"}\n",
        )?;
        let output = Command::new(exe)
            .args(["--test-crash", kind])
            .env("USERNAME", "privatePilot")
            .env("USERPROFILE", r"C:\Users\PrivatePilot")
            .output()?;
        assert!(!output.status.success());
        let report = fs::read_dir(&logs)?
            .flatten()
            .find(|p| p.file_name().to_string_lossy().starts_with("crash-"))
            .context("missing crash report")?;
        let s = fs::read_to_string(report.path())?;
        assert!(
            s.contains(code)
                && s.contains(raw)
                && s.contains("<USER>")
                && !s.to_lowercase().contains("privatepilot")
        );
    }
    Ok(())
}
