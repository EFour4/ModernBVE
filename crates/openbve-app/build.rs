//! Embed the launcher icon in the Windows executable as well as the winit windows.
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::imageops::{FilterType, resize};
use std::{env, fs, io, path::PathBuf, process::Command};

fn logo() -> io::Result<image::RgbaImage> {
    println!("cargo:rerun-if-changed=branding/ModernBVE.png");
    let mut img = image::open("branding/ModernBVE.png")
        .map_err(io::Error::other)?
        .into_rgba8();
    // The white outline was antialiased against opaque black. Recover its
    // coverage before resampling, stopping at the frame on each side so no
    // interior artwork is ever keyed out.
    let width = img.width();
    for y in 0..img.height() {
        for start in [0, width - 1] {
            for x in 0..width / 2 {
                let pixel = &mut img[(start.abs_diff(x), y)];
                if pixel[0] >= 245 {
                    break;
                }
                let coverage = if pixel[0] < 8 { 0 } else { pixel[0] };
                *pixel = image::Rgba([255, 255, 255, coverage]);
            }
        }
    }
    Ok(img)
}

fn main() -> io::Result<()> {
    for file in ["HEAD", "refs/heads/main", "packed-refs"] {
        if let Ok(output) = Command::new("git")
            .args(["rev-parse", "--git-path", file])
            .output()
            && output.status.success()
        {
            let p = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
            if p.is_file() {
                println!("cargo:rerun-if-changed={}", p.display());
            }
        }
    }
    if let Ok(output) = Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        && output.status.success()
    {
        println!(
            "cargo:rustc-env=MODERNBVE_COMMIT={}",
            String::from_utf8_lossy(&output.stdout).trim()
        );
    }
    let dir = PathBuf::from(
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing Cargo output directory"))?,
    );
    let img = logo()?;
    resize(&img, 128, 128, FilterType::Triangle)
        .save(dir.join("ModernBVE-128.png"))
        .map_err(io::Error::other)?;
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        img.save(dir.join("ModernBVE.png"))
            .map_err(io::Error::other)?;
    }
    println!("cargo:rerun-if-changed=branding/ModernBVE.rc");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return Ok(());
    }
    let sdk = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .map(|dir| dir.join("Windows Kits/10/bin"));
    let rc = sdk
        .and_then(|dir| dir.read_dir().ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let version = entry
                .file_name()
                .to_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let exe = entry.path().join("x64/rc.exe");
            exe.is_file().then_some((version, exe))
        })
        .max()
        .map_or_else(|| PathBuf::from("rc.exe"), |(_, exe)| exe);
    let mut frames = Vec::new();
    for n in [16, 24, 32, 48, 64, 128, 256] {
        let pixels = resize(&img, n, n, FilterType::Triangle);
        frames.push(
            IcoFrame::as_png(&pixels, n, n, image::ExtendedColorType::Rgba8)
                .map_err(io::Error::other)?,
        );
    }
    IcoEncoder::new(fs::File::create(dir.join("ModernBVE.ico"))?)
        .encode_images(&frames)
        .map_err(io::Error::other)?;
    fs::copy("branding/ModernBVE.rc", dir.join("ModernBVE.rc"))?;
    let output = dir.join("ModernBVE.res");
    let status = Command::new(rc)
        .current_dir(dir)
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("ModernBVE.rc")
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Windows resource compilation failed"));
    }
    println!("cargo:rustc-link-arg-bin=ModernBVE={}", output.display());
    Ok(())
}
