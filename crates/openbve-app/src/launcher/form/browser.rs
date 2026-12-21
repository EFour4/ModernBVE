//! formMain.Start.cs preview queue, Loading.GetDefaultTrainFolder and
//! Train.OpenBve/Plugin.cs:GetImage. Browsing never loads a train plugin.
use super::*;
use openbve_formats::{
    encoding::{TextEncoding, read_text},
    route::read_route,
    vfs::{combine_directory, combine_file},
};
use std::sync::mpsc::{self, Receiver, Sender};

pub(super) const ENCODINGS: [(&str, Option<TextEncoding>); 9] = [
    ("Auto", None),
    ("UTF-8", Some(TextEncoding::Utf8)),
    ("Shift-JIS", Some(TextEncoding::ShiftJis)),
    ("Big5", Some(TextEncoding::Big5)),
    ("GB18030", Some(TextEncoding::Gb18030)),
    ("EUC-KR", Some(TextEncoding::EucKr)),
    ("Windows-1252", Some(TextEncoding::Windows1252)),
    ("UTF-16 LE", Some(TextEncoding::Utf16Le)),
    ("UTF-16 BE", Some(TextEncoding::Utf16Be)),
];
pub(super) const RECENT: [&str; 2] = ["recentlyUsedRoutes", "recentlyUsedTrains"];

#[derive(Clone, Debug)]
pub(super) struct Item {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
}
pub(super) fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
// formMain.Start.cs PopulateRouteList / PopulateTrainList. An empty path
// represents the drive list, one level above a Windows volume root.
pub(super) fn parent(dir: &Path) -> Option<PathBuf> {
    dir.parent()
        .map(Path::to_owned)
        .or_else(|| (cfg!(windows) && dir.has_root()).then(PathBuf::new))
}
fn scan(dir: &Path, train: bool) -> Result<Vec<Item>> {
    #[cfg(windows)]
    if dir.as_os_str().is_empty() {
        return Ok(openbve_rhi::desktop::drive_roots()
            .map(|path| Item {
                name: path.display().to_string(),
                path,
                folder: true,
            })
            .collect());
    }
    let mut items = Vec::new();
    let entries = fs::read_dir(dir).with_context(|| {
        format!(
            "Cannot browse {}. Enter a folder path above or go up.",
            dir.display()
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let directory = kind.is_dir() || (kind.is_symlink() && path.is_dir());
        if !(directory
            || (!train
                && (kind.is_file() || (kind.is_symlink() && path.is_file()))
                && path.extension().is_some_and(|s| {
                    s.eq_ignore_ascii_case("csv") || s.eq_ignore_ascii_case("rw")
                })))
        {
            continue;
        }
        let folder = directory && !(train && existing(&path, "train.dat").is_some());
        items.push(Item {
            name: name(&path),
            path,
            folder,
        });
    }
    items.sort_by_cached_key(|i| (!i.folder, i.name.to_lowercase()));
    if let Some(up) = parent(dir) {
        items.insert(
            0,
            Item {
                path: up,
                name: "..".into(),
                folder: true,
            },
        );
    }
    Ok(items)
}

#[test]
fn mixed_case_legacy_layout_locates_train_and_route_assets() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let routes = temp.path().join("railway/Route");
    let objects = temp.path().join("railway/OBJECT");
    let train = temp.path().join("train/Mixed Case");
    for path in [&routes, &objects, &train] {
        fs::create_dir_all(path)?;
    }
    fs::write(train.join("TRAIN.DAT"), "")?;
    let root = train.parent().context("train root")?;
    let items = scan(root, true)?;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].name, "..");
    assert!(!items[1].folder);
    let resolved = default_train(&routes, "mixed case").context("missing suggested train")?;
    assert_eq!(resolved.canonicalize()?, train.canonicalize()?);
    let found = crate::assets::route_objects(&routes).context("missing object root")?;
    assert_eq!(found.canonicalize()?, objects.canonicalize()?);
    Ok(())
}

#[derive(Default)]
pub(super) struct Preview {
    pub text: String,
    pub image: Option<std::sync::Arc<image::RgbaImage>>,
    pub image_path: Option<PathBuf>,
    pub illustrations: Option<Illustrations>,
    pub suggestion: String,
    pub default_train: Option<PathBuf>,
}
fn decode_image(path: &Path, max_w: u32, max_h: u32) -> Option<std::sync::Arc<image::RgbaImage>> {
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let im = reader.decode().ok()?;
    Some(std::sync::Arc::new(im.thumbnail(max_w, max_h).to_rgba8()))
}
fn image(path: &Path) -> Option<std::sync::Arc<image::RgbaImage>> {
    decode_image(path, 960, 640)
}
pub(super) fn load_full_image(path: &Path) -> Option<std::sync::Arc<image::RgbaImage>> {
    decode_image(path, 2560, 1600)
}
fn existing(dir: &Path, name: &str) -> Option<PathBuf> {
    combine_file(dir, name)
        .ok()
        .map(|p| p.0)
        .filter(|p| p.is_file())
}
fn default_train(dir: &Path, suggestion: &str) -> Option<PathBuf> {
    if suggestion.is_empty() {
        return None;
    }
    let find = |base: &Path| {
        let path = combine_directory(base, suggestion).ok()?.0;
        existing(&path, "train.dat").map(|_| path)
    };
    if suggestion.starts_with('$')
        && let Some(path) = find(dir)
    {
        return Some(path);
    }
    dir.ancestors()
        .find_map(|folder| find(&combine_directory(folder, "Train").ok()?.0))
}

fn inspect(path: &Path, train: bool, encoding: Option<TextEncoding>) -> Result<Preview> {
    if train {
        anyhow::ensure!(existing(path, "train.dat").is_some(), "Missing train.dat");
        let text = if let Some(p) = ["train.txt", "readme.txt", "read me.txt"]
            .into_iter()
            .find_map(|n| existing(path, n))
        {
            read_text(&p, encoding)?.text
        } else {
            name(path)
        };
        let image_path = ["train.png", "train.gif", "train.bmp"]
            .into_iter()
            .find_map(|n| existing(path, n));
        let image = image_path.as_deref().and_then(image);
        Ok(Preview {
            text,
            image,
            image_path,
            ..Default::default()
        })
    } else {
        let route = read_route(path, encoding, 1)?;
        let illustrations = Some(Illustrations::new(&route, 800, 450)?);
        let dir = path.parent().context("Missing route folder")?;
        let suggestion = route.settings.train;
        let default_train = default_train(dir, &suggestion);
        let text = if route.settings.comment.is_empty() {
            name(path)
        } else {
            route.settings.comment
        };
        let image_path = existing(dir, &route.settings.image).or_else(|| {
            ["png", "bmp", "gif", "tiff", "tif", "jpeg", "jpg"]
                .into_iter()
                .map(|ext| path.with_extension(ext))
                .find(|p| p.is_file())
        });
        let image = image_path.as_deref().and_then(image);
        Ok(Preview {
            text,
            image,
            image_path,
            illustrations,
            suggestion,
            default_train,
        })
    }
}

// Each worker owns a mailbox. Ignore superseded requests and responses.
// A long parse cannot block folder navigation or create unbounded threads.
struct Worker<I, O> {
    send: Sender<(u64, I)>,
    receive: Receiver<(u64, Result<O>)>,
    generation: u64,
}
impl<I: Send + 'static, O: Send + 'static> Worker<I, O> {
    fn new(active: bool, task: impl Fn(I) -> Result<O> + Send + 'static) -> Result<Self> {
        let (send, jobs) = mpsc::channel::<(u64, I)>();
        let (done, receive) = mpsc::channel();
        if active {
            std::thread::Builder::new()
                .name("launcher preview".into())
                .spawn(move || {
                    while let Ok(job) = jobs.recv() {
                        let (id, input) = jobs.try_iter().last().unwrap_or(job);
                        if done.send((id, task(input))).is_err() {
                            break;
                        }
                    }
                })?;
        }
        Ok(Self {
            send,
            receive,
            generation: 0,
        })
    }
    fn queue(&mut self, input: I) {
        self.generation = self.generation.wrapping_add(1);
        let _ = self.send.send((self.generation, input));
    }
    fn poll(&self) -> Option<Result<O>> {
        self.receive
            .try_iter()
            .find_map(|(n, output)| (n == self.generation).then_some(output))
    }
}

// The index is just a warm start for the most recently visited folder.
// Refresh it on the browser worker, never in the user's route tree.
fn cache_index(path: &Path, dir: &Path, items: &[Item]) -> Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(settings())?;
    writeln!(tmp, "{}", dir.display())?;
    for row in items
        .iter()
        .filter(|i| i.name != ".." && !i.name.contains(['\t', '\r', '\n']))
    {
        writeln!(tmp, "{}\t{}", u8::from(row.folder), row.name)?;
    }
    tmp.persist(path)?;
    Ok(())
}
fn cached(path: &Path, dir: &Path) -> Vec<Item> {
    let Ok(data) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut lines = data.lines();
    if lines.next().map(Path::new) != Some(dir) {
        return Vec::new();
    }
    parent(dir)
        .map(|path| Item {
            path,
            name: "..".into(),
            folder: true,
        })
        .into_iter()
        .chain(lines.filter_map(|line| {
            let (folder, name) = line.split_once('\t')?;
            if Path::new(name).file_name()? != name {
                return None;
            }
            Some(Item {
                path: dir.join(name),
                name: name.into(),
                folder: folder == "1",
            })
        }))
        .collect()
}

struct Listing {
    dir: PathBuf,
    rows: Vec<Item>,
    select: Option<PathBuf>,
}

fn browse(mut dir: PathBuf, train: bool, typed: bool) -> Result<Listing> {
    let mut select = None;
    if typed && !dir.as_os_str().is_empty() {
        if train
            && dir
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("train.dat"))
            && dir.is_file()
        {
            dir.pop();
        }
        let direct = if train {
            existing(&dir, "train.dat").is_some()
        } else {
            dir.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("csv") || s.eq_ignore_ascii_case("rw"))
                && dir.is_file()
        };
        if direct {
            select = Some(dir.clone());
            dir.pop();
        }
    }
    Ok(Listing {
        rows: scan(&dir, train)?,
        dir,
        select,
    })
}

pub(super) struct Browser {
    pub root: PathBuf,
    pub dir: PathBuf,
    pub rows: Vec<Item>,
    pub recent: Vec<Item>,
    pub tab: usize,
    pub offset: usize,
    pub encoding: usize,
    pub highlighted: Option<usize>,
    pub selected: Option<PathBuf>,
    pub detail: Option<Preview>,
    pub detail_tab: usize,
    pub scan_error: String,
    pub error: String,
    pub loading: bool,
    history: Vec<(PathBuf, usize)>,
    scan: Worker<(PathBuf, bool), Listing>,
    preview: Worker<(PathBuf, usize), Preview>,
}
impl Browser {
    pub fn new(options: &Options, index: usize, active: bool) -> Result<Self> {
        let train = index == 1;
        let base = legacy();
        let subdir = if train { "Train" } else { "Railway/Route" };
        let root = combine_directory(&base, subdir).map_or_else(|_| base.join(subdir), |p| p.0);
        let section = if train { "train" } else { "route" };
        let dir = options
            .get("folders", section)
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| root.clone());
        let encoding = ENCODINGS
            .iter()
            .position(|e| Some(e.0) == options.get("encoding", section))
            .unwrap_or(0);
        let index_file = settings().join(format!("{section}-index.tsv"));
        let rows = if active {
            cached(&index_file, &dir)
        } else {
            Vec::new()
        };
        let mut scan = Worker::new(active, move |(path, typed)| {
            let listing = browse(path, train, typed)?;
            if !listing.dir.as_os_str().is_empty() && settings().is_dir() && !cfg!(test) {
                let _ = cache_index(&index_file, &listing.dir, &listing.rows);
            }
            Ok(listing)
        })?;
        if active {
            scan.queue((dir.clone(), false));
        }
        let preview = Worker::new(active, move |(path, encoding): (PathBuf, usize)| {
            inspect(&path, train, ENCODINGS[encoding].1)
        })?;
        let recent = options
            .recent(RECENT[index])
            .into_iter()
            .map(|path| Item {
                name: name(&path),
                folder: false,
                path,
            })
            .collect();
        Ok(Self {
            root,
            dir,
            rows,
            recent,
            tab: 0,
            offset: 0,
            encoding,
            highlighted: None,
            selected: None,
            detail: None,
            detail_tab: 0,
            scan_error: String::new(),
            error: String::new(),
            loading: active,
            history: vec![],
            scan,
            preview,
        })
    }
    pub fn items(&self) -> &[Item] {
        if self.tab == 1 {
            &self.recent
        } else {
            &self.rows
        }
    }
    pub fn folders(&self) -> Vec<PathBuf> {
        let mut list: Vec<PathBuf> = Vec::new();
        for path in std::iter::once(self.dir.as_path())
            .chain(self.history.iter().rev().map(|(path, _)| path.as_path()))
            .chain(self.recent.iter().filter_map(|item| item.path.parent()))
            .chain([self.root.as_path()])
        {
            if !list.iter().any(|dir| dir == path) {
                list.push(path.to_owned());
                if list.len() == 10 {
                    break;
                }
            }
        }
        list
    }
    pub fn can_back(&self) -> bool {
        !self.history.is_empty()
    }
    pub fn back(&mut self) {
        if let Some((path, offset)) = self.history.pop() {
            self.load(path, false, offset);
        }
    }
    pub fn navigate(&mut self, path: PathBuf, typed: bool) {
        if self.dir != path && self.scan_error.is_empty() {
            self.history.push((self.dir.clone(), self.offset));
        }
        self.load(path, typed, 0);
    }
    fn load(&mut self, path: PathBuf, typed: bool, offset: usize) {
        self.clear_selection();
        self.highlighted = None;
        self.dir = path;
        self.tab = 0;
        self.rows.clear();
        self.offset = offset;
        self.loading = true;
        self.scan_error.clear();
        self.scan.queue((self.dir.clone(), typed));
    }
    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.detail = None;
        self.error.clear();
        self.preview.generation = self.preview.generation.wrapping_add(1);
    }
    pub fn select_saved(&mut self, path: PathBuf, options: &Options, train: bool) {
        let saved = options.encoding_for(train, &path);
        self.encoding = ENCODINGS.iter().position(|e| e.1 == saved).unwrap_or(0);
        self.select(path);
    }
    pub fn select(&mut self, path: PathBuf) {
        self.highlighted = None;
        self.error.clear();
        self.detail = None;
        self.selected = Some(path.clone());
        self.preview.queue((path, self.encoding));
    }
    pub fn poll(&mut self, options: &mut Options, train: bool) -> Result<bool> {
        if let Some(result) = self.scan.poll() {
            self.loading = false;
            match result {
                Ok(listing) => {
                    self.dir = listing.dir;
                    self.rows = listing.rows;
                    if self.dir.is_absolute()
                        && let Some(path) =
                            self.dir.to_str().filter(|s| !s.contains([';', '\r', '\n']))
                    {
                        options.set("folders", if train { "train" } else { "route" }, path)?;
                    }
                    if let Some(path) = listing.select {
                        self.offset = self
                            .rows
                            .iter()
                            .position(|r| r.path == path)
                            .unwrap_or_default()
                            .saturating_sub(2);
                        self.select_saved(path, options, train);
                    }
                }
                Err(e) => {
                    self.rows.clear();
                    self.scan_error = format!("{e:#}");
                }
            }
        }
        if let Some(result) = self.preview.poll() {
            match result {
                Ok(data) => self.detail = Some(data),
                Err(e) => self.error = format!("{e:#}"),
            }
            return Ok(true);
        }
        Ok(false)
    }
    pub fn capture(&mut self, path: &Path, train: bool) -> Result<()> {
        self.dir = path.parent().context("preview folder")?.to_owned();
        self.scan.generation = self.scan.generation.wrapping_add(1);
        self.rows = scan(&self.dir, train)?;
        self.loading = false;
        self.selected = Some(path.into());
        self.detail = Some(inspect(path, train, ENCODINGS[self.encoding].1)?);
        self.offset = self
            .rows
            .iter()
            .position(|i| i.path == path)
            .unwrap_or_default()
            .saturating_sub(2);
        Ok(())
    }
}

#[test]
fn settings_preview_decodes_train_and_route() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let route = tmp.path().join("example.csv");
    let mut data = b"With Route\n.Comment ".to_vec();
    data.extend([0xa4, 0xa4, 0xa4, 0xe5]); // 中文 in Big5
    data.extend(b"\nWith Track\n0,.Pitch 0\n100,.Pitch 0");
    std::fs::write(&route, data)?;
    assert!(
        inspect(&route, false, Some(TextEncoding::Big5))?
            .text
            .contains("中文")
    );
    std::fs::write(tmp.path().join("train.dat"), [])?;
    std::fs::write(tmp.path().join("train.txt"), [0x93, 0xfa, 0x96, 0x7b])?;
    assert_eq!(
        inspect(tmp.path(), true, Some(TextEncoding::ShiftJis))?.text,
        "日本"
    );
    Ok(())
}
