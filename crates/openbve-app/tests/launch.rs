#![forbid(unsafe_code)]

use std::env;
use std::process::Command;

const APP: &str = env!("CARGO_BIN_EXE_ModernBVE");

#[test]
fn rejects_unknown_or_missing_lighting_mode() -> std::io::Result<()> {
    for args in [vec!["--rt"], vec!["--rt", "yes"]] {
        let output = Command::new(APP).args(args).output()?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--rt"));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn rt_off_initializes_raster_graph() -> std::io::Result<()> {
    let output = Command::new(APP).args(["--rt", "off"]).output()?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"Lighting graph ready (Raster)\n");
    Ok(())
}

#[test]
fn version_identifies_the_built_executable() -> std::io::Result<()> {
    let output = Command::new(APP).arg("--version").output()?;
    assert!(output.status.success(), "{output:?}");
    let expected = format!(
        "ModernBVE v1.14.1.4rs beta 4 Hotfix 1 ({}-{})\n",
        env::consts::ARCH,
        env::consts::OS
    );
    assert_eq!(output.stdout, expected.as_bytes());
    Ok(())
}

#[test]
fn version_does_not_silently_discard_launch_arguments() -> std::io::Result<()> {
    let output = Command::new(APP)
        .args(["--version", "/route=test.csv"])
        .output()?;
    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
    Ok(())
}
