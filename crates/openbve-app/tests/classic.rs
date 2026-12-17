//! Optional real-content captures. The launcher only reads descriptions,
//! illustrations and images. The driving tests here never load DLLs.
//! For ATS callbacks use legacy.rs on disposable copies separately.
#![cfg(windows)]
use anyhow::{Context, Result, ensure};
use std::{env, fs, path::Path, process::Command};

#[test]
fn classic_ui_hardware_matrix() -> Result<()> {
    let Some(root) = env::var_os("OPENBVE_CLASSIC_GOLDENS") else {
        return Ok(());
    };
    let root = Path::new(&root);
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/phase6-step2");
    fs::create_dir_all(&out)?;
    let eal=root.join("Railway/Route/港鐵東鐵線 MTR East Rail Line ver2024 - TGMT-EX/東鐵線南行 (羅湖→金鐘) [CBTC移動閉塞前車跟馳].csv");
    let tml = root.join("Railway/Route/TMLDN 20144.csv");
    let rtrain = root.join("Train/MTR R-Train EMU 2023 - TGMT-EX");
    let sp = root.join("Train/MTR TML SP1900 EMU");
    for (backend, rt) in [
        ("vulkan", "on"),
        ("vulkan", "off"),
        ("dx12", "on"),
        ("dx12", "off"),
        ("dx11", "off"),
    ] {
        for (tag, route, train, mode) in [
            ("EAL", &eal, &rtrain, "map"),
            ("TML", &tml, &sp, "gradient"),
            ("EAL", &eal, &rtrain, "timetable"),
            ("TML", &tml, &sp, "jump"),
        ] {
            let name = format!("{tag}-{mode}-{backend}-{rt}");
            let png = out.join(format!("{name}.png"));
            let child = Command::new(env!("CARGO_BIN_EXE_ModernBVE"))
                .env("MODERNBVE_CONTENT", root)
                .arg(format!("/route={}", route.display()))
                .arg(format!("/train={}", train.display()))
                .args([
                    "--backend",
                    backend,
                    "--rt",
                    rt,
                    "--require-hardware-gpu",
                    "--gpu-validation",
                    "--no-plugins",
                    "--preview",
                    mode,
                    "--dump-frame",
                ])
                .arg(&png)
                .output()
                .context("running UI capture")?;
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&child.stderr),
                String::from_utf8_lossy(&child.stdout)
            );
            fs::write(out.join(format!("{name}.log")), &log)?;
            ensure!(
                child.status.success()
                    && log.contains("adapter=Hardware")
                    && log.contains("validation=true"),
                "{name}: {log}"
            );
            for bad in [
                "TranslateYDamping",
                "VUID-",
                "Validation Error",
                "DEVICE_HUNG",
                "0x887A0006",
            ] {
                ensure!(!log.contains(bad), "{name}: {log}");
            }
            let image = image::open(png)?.into_rgb8();
            let at = |x, y| image.get_pixel(x, y).0;
            if matches!(mode, "map" | "gradient") {
                assert_eq!(image.dimensions(), (1200, 800));
                assert_eq!(at(2, 2), [192, 192, 192]);
                for x in [16, 143] {
                    for y in [16, 143] {
                        assert_eq!(at(x, y), [192, 192, 192], "logo corner {x}, {y}");
                    }
                }
                assert_eq!(at(1198, 1), [54, 137, 179]);
                // Sidebar button corners expose the blue panel, with an
                // opaque white centre and a partially covered curved edge.
                let panel = at(4, 176);
                for x in [8, 151] {
                    for y in [176, 201] {
                        assert_eq!(at(x, y), panel, "button corner {x}, {y}");
                    }
                }
                assert_eq!(at(20, 180), [255; 3]);
                assert_ne!(at(11, 176), panel);
                assert_ne!(at(11, 176), at(20, 176));
                ensure!(
                    image
                        .view(725, 117, 445, 275)
                        .pixels()
                        .filter(|(_, _, p)| p.0[0] < 100)
                        .count()
                        > 200,
                    "missing chart"
                );
            } else {
                assert_eq!(image.dimensions(), (640, 360));
                if mode == "timetable" {
                    assert_eq!(at(300, 4), [238; 3]);
                } else {
                    ensure!(
                        image
                            .pixels()
                            .filter(|p| p.0[2] > 100 && p.0[2] > p.0[0].saturating_add(40))
                            .count()
                            > 500,
                        "missing menu selection"
                    );
                }
            }
            eprintln!("Verified {name}");
        }
    }
    Ok(())
}
use image::GenericImageView;
