//! Embed the launcher icon in the Windows executable as well as the winit windows.
use std::{env, io, path::PathBuf, process::Command};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=branding/ModernBVE.ico");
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
    let output = PathBuf::from(
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing Cargo output directory"))?,
    )
    .join("ModernBVE.res");
    let status = Command::new(rc)
        .current_dir("branding")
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
