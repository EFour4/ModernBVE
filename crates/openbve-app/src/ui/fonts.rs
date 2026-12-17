//! Keep regular and bold faces first, followed by language fallbacks.
use ab_glyph::FontArc;
use std::path::PathBuf;
use std::sync::LazyLock;

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let root = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into()))
        .join("Fonts");
    [
        "segoeui.ttf",
        "segoeuib.ttf",
        "msjh.ttc",
        "YuGothM.ttc",
        "meiryo.ttc",
        "msgothic.ttc",
        "msyh.ttc",
        "seguisym.ttf",
    ]
    .map(|f| root.join(f))
    .into()
}

#[cfg(target_os = "macos")]
fn candidates() -> Vec<PathBuf> {
    let root = PathBuf::from("/System/Library/Fonts");
    [
        "Supplemental/Arial.ttf",
        "Supplemental/Arial Bold.ttf",
        "Helvetica.ttc",
        "PingFang.ttc",
        "Hiragino Sans GB.ttc",
        "ヒラギノ角ゴシック W3.ttc",
        "Apple Symbols.ttf",
    ]
    .map(|f| root.join(f))
    .into()
}

#[cfg(target_os = "linux")]
fn candidates() -> Vec<PathBuf> {
    let mut paths = vec![];
    for pattern in [
        "sans-serif",
        "sans-serif:style=Bold",
        "sans-serif:lang=zh-hk",
        "sans-serif:lang=ja",
    ] {
        if let Ok(output) = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", pattern])
            .output()
            && output.status.success()
            && let Ok(path) = String::from_utf8(output.stdout)
        {
            paths.push(PathBuf::from(path));
        }
    }
    let root = PathBuf::from("/usr/share/fonts");
    paths.extend(
        [
            "truetype/dejavu/DejaVuSans.ttf",
            "truetype/dejavu/DejaVuSans-Bold.ttf",
            "opentype/noto/NotoSansCJK-Regular.ttc",
            "noto-cjk/NotoSansCJK-Regular.ttc",
        ]
        .map(|f| root.join(f)),
    );
    paths
}

// CJK collections can total tens of MiB. The launcher, loading screen and
// in-game HUD share the same immutable faces and keep separate glyph atlases.
pub(super) fn load() -> &'static [FontArc] {
    static FONTS: LazyLock<Vec<FontArc>> = LazyLock::new(load_faces);
    &FONTS
}

fn load_faces() -> Vec<FontArc> {
    let mut seen = std::collections::HashSet::new();
    let custom = std::env::var_os("MODERNBVE_FONT").map(PathBuf::from);
    custom
        .into_iter()
        .chain(candidates())
        .filter(|path| path.is_absolute() && seen.insert(path.clone()))
        .filter_map(|path| FontArc::try_from_vec(std::fs::read(path).ok()?).ok())
        .collect()
}
