//! Execute the desktop binary without a window, including the real x86 worker.
#![cfg(windows)]
#![forbid(unsafe_code)]
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};

fn number(line: &str, key: &str) -> Result<f64> {
    Ok(line
        .split_whitespace()
        .filter_map(|field| field.split_once('='))
        .find(|(k, _)| *k == key)
        .with_context(|| format!("missing {key} in {line}"))?
        .1
        .parse()?)
}

#[test]
fn drive_to_harbour_with_ats_and_audio() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = tempfile::Builder::new().prefix("Harbour test ").tempdir()?;
    let dir = tmp.path();
    let build = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(root.join("../openbve-plugin-host/worker/build.ps1"))
        .arg("-Output")
        .arg(dir)
        .arg("-Fixtures")
        .output()?;
    ensure!(build.status.success(), "worker build failed {build:?}");
    fs::copy(root.join("demo/train.dat"), dir.join("train.dat"))?;
    fs::copy(
        root.join("../openbve-audio/tests/fixtures/tone.wav"),
        dir.join("Run0.wav"),
    )?;
    fs::write(dir.join("ats.cfg"), "Pass.dll\r\n")?;
    for (backend, mode, sep) in [
        ("dx11", "on", ":"),
        ("dx12", "auto", "="),
        ("vulkan", "off", ":"),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_ModernBVE"))
            .env(
                "OPENBVE_PLUGIN_WORKER",
                dir.join("openbve-plugin-worker.exe"),
            )
            .arg(format!(
                "/route{sep}{}",
                root.join("demo/route.csv").display()
            ))
            .arg(format!("/train{sep}{}", dir.display()))
            .args([
                "--backend",
                backend,
                "--rt",
                mode,
                "--headless-frames",
                "45",
                "--headless-hz",
                "1",
            ])
            .output()?;
        if backend == "vulkan"
            && !run.status.success()
            && String::from_utf8_lossy(&run.stderr).contains("graphics adapter unavailable")
        {
            eprintln!("Vulkan unavailable {run:?}");
            continue;
        }
        ensure!(run.status.success(), "launch failed {run:?}");
        let line = String::from_utf8(run.stdout)?;
        eprintln!("{line}");
        assert!(line.to_lowercase().starts_with(backend));
        if backend == "dx11" || mode == "off" {
            assert!(line.contains("Raster"));
        }
        for (name, n) in [
            ("frames", 45.),
            ("ticks", 5400.),
            ("beacons", 1.),
            ("plugin_calls", 5400.),
            ("panel0", 5401.),
            ("samples", 2160000.),
        ] {
            assert_eq!(number(&line, name)?, n, "{line}");
        }
        assert!(number(&line, "max_speed")? > 5.);
        assert!((number(&line, "position")? - 180.).abs() < 5.);
        assert!(number(&line, "speed")?.abs() < 0.03);
        assert!(line.contains("boarding=Harbour doors=[0.0, 1.0]"));
        assert!(number(&line, "peak")? > 0.);
        assert!(number(&line, "covered")? > 1000.);
    }
    // The native fixture applies notch 3 (automatic air emergency) against
    // the same AI's power request. Its returned handles must reach physics.
    fs::write(dir.join("ats.cfg"), "Native.dll")?;
    let stopped = Command::new(env!("CARGO_BIN_EXE_ModernBVE"))
        .env(
            "OPENBVE_PLUGIN_WORKER",
            dir.join("openbve-plugin-worker.exe"),
        )
        .arg(format!("/train={}", dir.display()))
        .args([
            "--backend",
            "dx11",
            "--headless-frames",
            "2",
            "--headless-hz",
            "1",
        ])
        .output()?;
    ensure!(
        stopped.status.success(),
        "native ATS launch failed {stopped:?}"
    );
    let line = String::from_utf8(stopped.stdout)?;
    assert_eq!(number(&line, "plugin_calls")?, 240.);
    assert_eq!(number(&line, "max_speed")?, 0.);
    Ok(())
}
