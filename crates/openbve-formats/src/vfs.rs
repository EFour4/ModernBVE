//! BVE paths from `reference/OpenBVE-master/source/OpenBveApi/System/Path.cs`.
//! The text entry points apply the trim/comment pass in
//! `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/CSVB3D/CSVB3DFile.cs`
//! and `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/CFG/ConfigFile.cs`.
//! XML readers can use combine_literal_file to keep semicolons in filenames.
//! Directory component matching adapts Studio's bve-core/src/assets.rs.

use crate::{FormatError, ResolvedAssetPath};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, FormatError>;

fn bad(path: &Path, message: &str) -> FormatError {
    FormatError::Path {
        path: path.to_owned(),
        message: message.into(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Directory,
}

impl Kind {
    fn matches(self, p: &Path) -> bool {
        match self {
            Self::File => p.is_file(),
            Self::Directory => p.is_dir(),
        }
    }
}

/// An optional content-pack boundary shared by sibling Object and Train folders.
/// The unrestricted combine functions follow C# and return the final candidate
/// even if missing. Use this type for resolution inside a chosen package.
#[derive(Debug, Clone)]
pub struct AssetVfs {
    root: PathBuf,
}
impl AssetVfs {
    pub fn new(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(|e| FormatError::io(root, e))?;
        if !root.is_dir() {
            return Err(bad(&root, "expected a package directory"));
        }
        Ok(Self { root })
    }
    pub fn file(&self, base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
        self.resolve(base, relative, Kind::File)
    }
    pub fn directory(&self, base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
        self.resolve(base, relative, Kind::Directory)
    }
    fn resolve(&self, base: &Path, relative: &str, kind: Kind) -> Result<ResolvedAssetPath> {
        let base = if base.is_absolute() {
            base.to_owned()
        } else {
            self.root.join(base)
        };
        let base = base.canonicalize().map_err(|e| FormatError::io(&base, e))?;
        if !base.starts_with(&self.root) || !base.is_dir() {
            return Err(bad(&base, "invalid package base directory"));
        }
        combine(&base, clean(relative), kind, Some(&self.root))
    }
}

fn clean(s: &str) -> &str {
    s.split_once(';').map_or(s, |v| v.0).trim()
}

pub fn combine_file(base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
    combine_literal_file(base, clean(relative))
}

pub fn combine_literal_file(base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
    combine(base, relative, Kind::File, None)
}

pub fn combine_directory(base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
    combine(base, clean(relative), Kind::Directory, None)
}

/// CombineDirectory with allowQueryStr enabled. The returned suffix is
/// metadata for the caller, not part of an on-disk directory name.
pub fn combine_directory_with_query(base: &Path, relative: &str) -> Result<ResolvedAssetPath> {
    let text = clean(relative);
    if !text.contains("??")
        && let Some((directory, query)) = text.split_once('?')
    {
        let mut path = combine_directory(base, directory)?.0;
        path.as_mut_os_string().push("?");
        path.as_mut_os_string().push(query);
        return Ok(ResolvedAssetPath(path));
    }
    combine_directory(base, text)
}

fn combine(
    base: &Path,
    relative: &str,
    kind: Kind,
    root: Option<&Path>,
) -> Result<ResolvedAssetPath> {
    if base.as_os_str().is_empty() {
        return Err(bad(base, "empty base directory"));
    }
    // A run of ?? alternatives is a short-circuiting choice. Do not validate
    // or touch a later path when an earlier one already exists.
    let mut alternatives = relative.split("??").peekable();
    while let Some(name) = alternatives.next() {
        let name = if relative.contains("??") {
            name.trim()
        } else {
            name
        };
        let path = resolve_one(base, name, kind, root)?;
        if alternatives.peek().is_none() || kind.matches(&path) {
            return Ok(ResolvedAssetPath(path));
        }
    }
    Err(bad(base, "empty asset reference"))
}

fn resolve_one(base: &Path, name: &str, kind: Kind, root: Option<&Path>) -> Result<PathBuf> {
    if name.is_empty() || name.contains([':', '*', '?', '"', '<', '>', '|', '\0']) {
        return Err(bad(
            Path::new(name),
            "empty reference or forbidden character",
        ));
    }
    let mut path = std::path::absolute(base).map_err(|e| FormatError::io(base, e))?;
    let mut components = name.split(['/', '\\']).filter(|s| !s.is_empty()).peekable();
    if components.peek().is_none() && kind == Kind::File {
        return Err(bad(&path, "missing filename"));
    }
    while let Some(part) = components.next() {
        let last_file = kind == Kind::File && components.peek().is_none();
        if part.bytes().all(|b| b == b'.') {
            if last_file {
                return Err(bad(&path, "file reference ends in a directory"));
            }
            for _ in 1..part.len() {
                if root == Some(path.as_path()) || !path.pop() {
                    return Err(bad(&path, "parent above asset root"));
                }
            }
        } else {
            path = child(
                &path,
                part,
                if last_file {
                    Kind::File
                } else {
                    Kind::Directory
                },
            )?;
            if let Some(root) = root {
                match fs::symlink_metadata(&path) {
                    Ok(_) => {
                        let canonical =
                            path.canonicalize().map_err(|e| FormatError::io(&path, e))?;
                        if !canonical.starts_with(root) {
                            return Err(bad(&path, "reference outside asset root"));
                        }
                        path = canonical;
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(FormatError::io(&path, e)),
                }
            }
        }
    }
    Ok(path)
}

// StringComparison.OrdinalIgnoreCase uses simple, invariant case mappings.
// Full-string uppercasing can turn a single letter into several (ß -> SS).
fn same_name(left: &str, right: &str) -> bool {
    fn upper(c: char) -> char {
        if matches!(c, 'ı' | 'ſ') {
            return c;
        }
        let mut mapping = c.to_uppercase();
        match (mapping.next(), mapping.next()) {
            (Some(single), None) => single,
            _ => c,
        }
    }
    left.eq_ignore_ascii_case(right) || left.chars().map(upper).eq(right.chars().map(upper))
}

fn child(dir: &Path, name: &str, kind: Kind) -> Result<PathBuf> {
    let direct = dir.join(name);
    if kind.matches(&direct) {
        // Canonicalization restores on-disk casing on case-insensitive Windows volumes.
        #[cfg(windows)]
        if let Ok(path) = direct.canonicalize()
            && let Some(actual) = path.file_name()
            && actual.to_str().is_some_and(|s| same_name(s, name))
        {
            return Ok(dir.join(actual));
        }
        return Ok(direct);
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(direct);
        }
        Err(e) => return Err(FormatError::io(dir, e)),
    };
    let mut found: Option<PathBuf> = None;
    for entry in entries {
        let entry = entry.map_err(|e| FormatError::io(dir, e))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|s| same_name(s, name))
            && kind.matches(&entry.path())
            && found.as_ref().is_none_or(|prior| entry.path() < *prior)
        {
            found = Some(entry.path());
        }
    }
    Ok(found.unwrap_or(direct))
}
