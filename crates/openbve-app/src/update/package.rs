//! The Windows portable ZIP contains files under one versioned directory.
//! Never replace a whole installation directory or recursively copy user data.
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
};

const APP: &str = "ModernBVE.exe";
const REQUIRED: &[&str] = &[
    APP,
    "modernbve-mcp.exe",
    "dxcompiler.dll",
    "dxil.dll",
    "worker/openbve-plugin-worker.exe",
    "worker/OpenBveApi.dll",
    "temporal/ModernBVETemporal.dll",
    "assets/Languages/en-US.xlf",
    "RELEASE_NOTES.md",
];
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

fn outside_content(path: &Path) -> bool {
    !path.iter().any(|c| {
        [
            "LegacyContent",
            "OpenBVE-master",
            "UserData",
            "Railway",
            "Train",
        ]
        .iter()
        .any(|name| c.eq_ignore_ascii_case(name))
    })
}

pub fn portable(root: &Path) -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
        && root.is_absolute()
        && outside_content(root)
        && root.canonicalize().is_ok_and(|path| outside_content(&path))
        && REQUIRED.iter().all(|name| root.join(name).is_file())
}

fn safe_file(name: &str) -> bool {
    let allowed = match name.split_once('/') {
        Some((dir, _)) => matches!(dir, "assets" | "worker" | "licenses" | "docs" | "temporal"),
        None => matches!(
            name,
            APP | "modernbve-mcp.exe"
                | "dxcompiler.dll"
                | "dxil.dll"
                | "install-temporal.ps1"
                | "README.md"
                | "CHANGELOG.md"
                | "RELEASE_NOTES.md"
                | "LICENSE"
                | "LICENSE-OpenBVE-BSD"
                | "LICENSE-Fidelity-MIT"
                | "LICENSE-Studio-MIT"
        ),
    };
    allowed
        && outside_content(Path::new(name))
        && name.len() <= 512
        && name.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(['\\', ':', '?', '*', '<', '>', '"', '|'])
                && !part.chars().any(char::is_control)
                && !matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !((stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.chars().count() == 4)
        })
}

fn stage(data: &[u8], folder: &str, staged: &Path) -> Result<Vec<PathBuf>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    ensure!(zip.len() <= 20000, "Too many files");
    let prefix = format!("{folder}/");
    let mut remaining = MAX_BYTES;
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        let name = entry
            .name()
            .strip_prefix(&prefix)
            .context("Wrong ZIP directory")?;
        ensure!(
            entry.is_file()
                && !entry.is_symlink()
                && safe_file(name)
                && seen.insert(name.to_lowercase()),
            "Unexpected ZIP path"
        );
        let size = entry.size();
        remaining = remaining
            .checked_sub(size)
            .context("Expansion limit exceeded")?;
        let path = PathBuf::from(name);
        let dest = staged.join(&path);
        fs::create_dir_all(dest.parent().context("Missing directory")?)?;
        let mut out = fs::File::create_new(dest)?;
        ensure!(
            io::copy(&mut entry.take(size + 1), &mut out)? == size,
            "ZIP size mismatch"
        );
        files.push(path);
    }
    for name in REQUIRED {
        ensure!(
            staged.join(name).metadata()?.len() > 0,
            "Incomplete release"
        );
    }
    files.sort_by_key(|file| file == Path::new(APP));
    Ok(files)
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes NTFS junctions as well as symbolic links.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

// Reject existing redirects, including broken links. Never truncate an
// existing destination (it could be hard-linked to a user's original file).
fn validate(root: &Path, relative: &Path) -> Result<()> {
    let mut cursor = root.to_owned();
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        cursor.push(part);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => ensure!(
                !linked(&meta)
                    && if parts.peek().is_none() {
                        meta.is_file()
                    } else {
                        meta.is_dir()
                    },
                "Unexpected file type at {}",
                cursor.display()
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn replace(root: &Path, staged: &Path, files: &[PathBuf]) -> Result<()> {
    for path in files {
        validate(root, path)?;
    }
    let backup = tempfile::Builder::new()
        .prefix(".modernbve-previous-")
        .tempdir_in(root)?;
    let mut undo = Vec::new();
    let result: Result<()> = (|| {
        for path in files {
            let dst = root.join(path);
            let old = backup.path().join(path);
            fs::create_dir_all(dst.parent().context("Missing parent")?)?;
            let saved = if dst.try_exists()? {
                fs::create_dir_all(old.parent().context("Missing backup directory")?)?;
                fs::rename(&dst, &old)?;
                Some(old)
            } else {
                None
            };
            undo.push((dst.clone(), saved));
            fs::rename(staged.join(path), dst)?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut failed = false;
        for (dst, old) in undo.into_iter().rev() {
            if let Err(e) = fs::remove_file(&dst) {
                failed |= e.kind() != io::ErrorKind::NotFound;
            }
            if let Some(saved) = old {
                failed |= fs::rename(saved, dst).is_err();
            }
        }
        if failed {
            let recovery = backup.keep();
            return Err(err.context(format!("Restore files from {}", recovery.display())));
        }
        return Err(err.context("Could not replace application files. Reverted changes."));
    }
    Ok(())
}

pub fn install(root: &Path, folder: &str, data: &[u8]) -> Result<()> {
    ensure!(
        portable(root),
        "A portable Windows x64 installation is required"
    );
    validate(root, Path::new(".modernbve-update.lock"))?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".modernbve-update.lock"))?;
    lock.try_lock()?;
    let stage_dir = tempfile::Builder::new()
        .prefix(".modernbve-stage-")
        .tempdir_in(root)?;
    let files = stage(data, folder, stage_dir.path())?;
    replace(root, stage_dir.path(), &files)
}

#[cfg(test)]
pub(super) fn test_layout(root: &Path) -> Result<()> {
    for file in REQUIRED {
        let path = root.join(file);
        fs::create_dir_all(path.parent().context("parent")?)?;
        fs::write(path, b"original")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture(extra: &str) -> Result<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in REQUIRED.iter().copied().chain([extra]) {
            zip.start_file(
                format!("release/{name}"),
                zip::write::SimpleFileOptions::default(),
            )?;
            zip.write_all(b"new")?;
        }
        Ok(zip.finish()?.into_inner())
    }

    #[test]
    fn only_application_files_can_be_replaced() -> Result<()> {
        for path in [
            "Settings/options.cfg",
            "assets/LegacyContent/object.csv",
            "assets/../../bad",
            "assets/C:/bad",
            "worker/CON.txt",
            "docs/.",
            "worker/..\\bad",
            "assets/bad:stream",
            "LegacyContent/train.dat",
            "logs/latest.log",
        ] {
            assert!(!safe_file(path), "{path}");
        }
        let tmp = tempfile::tempdir()?;
        assert!(stage(&fixture("Settings/options.cfg")?, "release", tmp.path()).is_err());
        assert!(!tmp.path().join("Settings").exists());
        Ok(())
    }

    #[test]
    fn failure_partway_through_restores_previous_files() -> Result<()> {
        let root = tempfile::tempdir()?;
        test_layout(root.path())?;
        let tmp = tempfile::tempdir_in(root.path())?;
        let files = stage(&fixture("docs/readme.md")?, "release", tmp.path())?;
        assert_eq!(files.last().context("main")?, Path::new(APP));
        fs::remove_file(tmp.path().join(APP))?;
        assert!(replace(root.path(), tmp.path(), &files).is_err());
        for name in REQUIRED {
            assert_eq!(fs::read(root.path().join(name))?, b"original");
        }
        assert!(!root.path().join("docs/readme.md").exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn portable_upgrade_with_a_running_windows_executable() -> Result<()> {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        test_layout(root)?;
        let app = root.join(APP);
        // Hold a real executable image open without touching this test runner.
        fs::copy(
            PathBuf::from(std::env::var_os("SystemRoot").context("Windows")?)
                .join("System32/find.exe"),
            &app,
        )?;
        let mut process = Command::new(&app)
            .raw_arg(r#""unused""#)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()?;
        let result = install(root, "release", &fixture("docs/readme.md")?);
        let running = process.try_wait()?.is_none();
        process.wait()?;
        assert!(running);
        result?;
        assert_eq!(fs::read(&app)?, b"new");
        Ok(())
    }
}
