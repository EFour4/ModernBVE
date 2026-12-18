//! NetPlugin.cs:81–92 supplies both plugin and train directories. Preserve
//! that layout in a private copy so logs and settings never need writing back.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) struct Session {
    _root: tempfile::TempDir,
    pub train: PathBuf,
    pub plugin: PathBuf,
}

impl Session {
    pub fn new(folder: &Path, plugin: &Path) -> Result<Self> {
        Self::in_directory(folder, plugin, &std::env::temp_dir())
    }

    fn in_directory(folder: &Path, plugin: &Path, base: &Path) -> Result<Self> {
        let source = folder.canonicalize()?;
        let base = base.canonicalize()?;
        ensure!(
            !base.starts_with(&source) && !in_content(&base),
            "temporary directory must be outside installed content"
        );
        let dll = plugin.canonicalize()?;
        let relative = dll
            .strip_prefix(&source)
            .context("plugin outside train directory")?;
        let root = tempfile::Builder::new().prefix("bve-").tempdir_in(base)?;
        let train = root
            .path()
            .join(source.file_name().context("expected a train directory")?);
        copy_train(&source, &train)
            .with_context(|| format!("preparing private copy of {}", source.display()))?;
        let plugin = train.join(relative);
        ensure!(plugin.is_file(), "plugin missing from private copy");
        if plugin
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("DetailManager.dll"))
        {
            stage_detail_modules(&plugin.with_file_name("detailmodules.txt"))?;
        }
        Ok(Self {
            _root: root,
            train,
            plugin,
        })
    }
}

// DetailManager forwards each module's output to the next module as driver
// input. Loading the same stateful SelTrac image repeatedly feeds a service
// brake request back into its own driver override. Normalize the private
// manifest only, preserving the original bytes of every other entry.
fn stage_detail_modules(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Ok(());
    }
    let source = fs::read(path)?;
    let mut seen = 0;
    let mut result = Vec::new();
    for line in source.split_inclusive(|b| *b == b'\n') {
        if line.trim_ascii().eq_ignore_ascii_case(b"kcrwr_seltrac.dll") {
            seen += 1;
            if seen > 1 {
                continue;
            }
        }
        result.extend_from_slice(line);
    }
    if seen > 1 {
        eprintln!(
            "ATS private DetailManager manifest: loading kcrwr_seltrac.dll once ({seen} identical entries)"
        );
        fs::write(path, result)?;
    }
    Ok(())
}

fn copy_train(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let destination = target.join(entry.file_name());
        let meta = fs::symlink_metadata(&path)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // FILE_ATTRIBUTE_REPARSE_POINT includes junctions. Do not
            // follow a link back to an installed directory.
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "cannot copy reparse point {}",
                path.display()
            );
        }
        if meta.is_dir() {
            copy_train(&path, &destination)?;
        } else {
            ensure!(meta.is_file(), "expected regular file {}", path.display());
            // Never hard-link files that a plugin might write to.
            fs::copy(&path, &destination).with_context(|| format!("copying {}", path.display()))?;
        }
    }
    Ok(())
}

fn in_content(path: &Path) -> bool {
    path.iter().any(|part| {
        part.eq_ignore_ascii_case("LegacyContent") || part.eq_ignore_ascii_case("OpenBVE-master")
    })
}

pub(crate) fn check_capture(path: &Path, train: Option<&Path>, route: Option<&Path>) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    let resolved = match fs::symlink_metadata(&absolute) {
        Ok(_) => absolute.canonicalize()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => absolute
            .parent()
            .context("capture directory")?
            .canonicalize()?
            .join(absolute.file_name().context("capture filename")?),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        !in_content(&absolute) && !in_content(&resolved),
        "choose a capture location outside LegacyContent and OpenBVE-master"
    );
    if let Some(train) = train {
        ensure!(
            !resolved.starts_with(train.canonicalize()?),
            "choose a capture location outside the train folder"
        );
    }
    if let Some(route) = route {
        ensure!(
            resolved != route.canonicalize()?,
            "cannot overwrite the route with a capture"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_manager_cannot_feed_seltrac_its_own_brakes() -> Result<()> {
        let base = tempfile::tempdir()?;
        let source = base.path().join("LegacyContent/Train/SP1900/plugin");
        fs::create_dir_all(&source)?;
        let dll = source.join("DetailManager.dll");
        fs::write(&dll, b"manager")?;
        let config = source.join("detailmodules.txt");
        let bytes = format!(
            "OS_Ats1.dll\r\n{}Other.dll\r\nOther.dll\r\n",
            "kcrwr_seltrac.dll\r\n".repeat(12)
        );
        fs::write(&config, &bytes)?;
        let session = Session::in_directory(source.parent().context("train")?, &dll, base.path())?;
        assert_eq!(
            fs::read_to_string(session.plugin.with_file_name("detailmodules.txt"))?,
            "OS_Ats1.dll\r\nkcrwr_seltrac.dll\r\nOther.dll\r\nOther.dll\r\n"
        );
        assert_eq!(fs::read_to_string(config)?, bytes);
        Ok(())
    }

    #[test]
    fn plugin_writes_are_private_and_disposable() -> Result<()> {
        let root = tempfile::tempdir()?;
        let train = root.path().join("LegacyContent/Train/R-Train");
        let plugin = train.join("plugin/TGMTNetBridge.dll");
        fs::create_dir_all(train.join("plugin"))?;
        fs::write(&plugin, [0, 255, 2, 44])?;
        fs::write(train.join("ats.cfg"), b"plugin\\TGMTNetBridge.dll\r\n")?;
        let config = train.join("plugin/TGMTConfig.txt");
        fs::write(&config, b"original")?;
        let session = Session::in_directory(&train, &plugin, root.path())?;
        assert_eq!(fs::read(&session.plugin)?, [0, 255, 2, 44]);
        assert_eq!(
            fs::read(session.train.join("ats.cfg"))?,
            fs::read(train.join("ats.cfg"))?
        );
        let staged = session.train.clone();
        fs::write(session.plugin.with_file_name("TGMTConfig.txt"), b"changed")?;
        fs::write(session.plugin.with_file_name("tgmt_debug.log"), b"startup")?;
        drop(session);
        assert!(!staged.exists());
        assert_eq!(fs::read(config)?, b"original");
        assert!(!plugin.with_file_name("tgmt_debug.log").exists());
        assert!(Session::in_directory(&train, &plugin, &train).is_err());
        Ok(())
    }

    #[test]
    fn captures_cannot_overwrite_content() -> Result<()> {
        let root = tempfile::tempdir()?;
        let assets = root.path().join("legacycontent/Railway");
        let train = root.path().join("another train");
        fs::create_dir_all(&assets)?;
        fs::create_dir(&train)?;
        let image = assets.join("existing.png");
        fs::write(&image, b"keep")?;
        assert!(check_capture(&image, None, None).is_err());
        assert!(check_capture(&assets.join("new.png"), None, None).is_err());
        assert!(check_capture(&train.join("new.png"), Some(&train), None).is_err());
        check_capture(&root.path().join("frame.png"), Some(&train), None)?;
        Ok(())
    }
}
