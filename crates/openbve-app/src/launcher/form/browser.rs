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
fn scan(root: &Path, dir: &Path, train: bool) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let entries = fs::read_dir(dir).with_context(|| {
        format!(
            "Cannot browse {}. Set MODERNBVE_CONTENT to the folder containing Railway and Train.",
            dir.display()
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = entry.file_type()?;
        let directory = kind.is_dir();
        if !(directory
            || (!train
                && kind.is_file()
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
    if dir != root
        && let Some(up) = dir.parent()
    {
        items.insert(
            0,
            Item {
                path: up.into(),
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
    let items = scan(root, root, true)?;
    assert_eq!(items.len(), 1);
    assert!(!items[0].folder);
    let resolved = default_train(&routes, "mixed case").context("missing suggested train")?;
    assert_eq!(resolved.canonicalize()?, train.canonicalize()?);
    let found = crate::assets::route_objects(&routes).context("missing object root")?;
    assert_eq!(found.canonicalize()?, objects.canonicalize()?);
    Ok(())
}

#[derive(Default)]
pub(super) struct Preview {
    pub text: String,
    pub image: Option<image::RgbaImage>,
    pub illustrations: Option<Illustrations>,
    pub suggestion: String,
    pub default_train: Option<PathBuf>,
}
fn image(path: &Path) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let im = reader.decode().ok()?;
    Some(im.thumbnail(960, 640).to_rgba8())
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
        let image = ["train.png", "train.gif", "train.bmp"]
            .into_iter()
            .find_map(|n| image(&existing(path, n)?));
        Ok(Preview {
            text,
            image,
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
        let image = existing(dir, &route.settings.image)
            .and_then(|p| image(&p))
            .or_else(|| {
                ["png", "bmp", "gif", "tiff", "tif", "jpeg", "jpg"]
                    .into_iter()
                    .find_map(|ext| image(&path.with_extension(ext)))
            });
        Ok(Preview {
            text,
            image,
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
    fn new(task: impl Fn(I) -> Result<O> + Send + 'static) -> Result<Self> {
        let (send, jobs) = mpsc::channel::<(u64, I)>();
        let (done, receive) = mpsc::channel();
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
    for row in items.iter().filter(|i| i.name != "..") {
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
    lines
        .filter_map(|line| {
            let (folder, name) = line.split_once('\t')?;
            if Path::new(name).file_name()? != name {
                return None;
            }
            Some(Item {
                path: dir.join(name),
                name: name.into(),
                folder: folder == "1",
            })
        })
        .collect()
}

pub(super) struct Browser {
    pub root: PathBuf,
    pub dir: PathBuf,
    pub rows: Vec<Item>,
    pub recent: Vec<Item>,
    pub tab: usize,
    pub offset: usize,
    pub encoding: usize,
    pub selected: Option<PathBuf>,
    pub detail: Option<Preview>,
    pub detail_tab: usize,
    pub scroll: usize,
    pub scan_error: String,
    pub error: String,
    pub loading: bool,
    scan: Worker<PathBuf, Vec<Item>>,
    preview: Worker<(PathBuf, usize), Preview>,
}
impl Browser {
    pub fn new(options: &Options, index: usize) -> Result<Self> {
        let train = index == 1;
        let base = legacy();
        let subdir = if train { "Train" } else { "Railway/Route" };
        let root = combine_directory(&base, subdir).map_or_else(|_| base.join(subdir), |p| p.0);
        let section = if train { "train" } else { "route" };
        let dir = options
            .get("folders", section)
            .map(PathBuf::from)
            .filter(|d| d.starts_with(&root))
            .unwrap_or_else(|| root.clone());
        let encoding = ENCODINGS
            .iter()
            .position(|e| Some(e.0) == options.get("encoding", section))
            .unwrap_or(0);
        let base = root.clone();
        let index_file = settings().join(format!("{section}-index.tsv"));
        let rows = cached(&index_file, &dir);
        let mut scan = Worker::new(move |path: PathBuf| {
            let rows = scan(&base, &path, train)?;
            if settings().is_dir() && !cfg!(test) {
                let _ = cache_index(&index_file, &path, &rows);
            }
            Ok(rows)
        })?;
        scan.queue(dir.clone());
        let preview = Worker::new(move |(path, encoding): (PathBuf, usize)| {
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
            selected: None,
            detail: None,
            detail_tab: 0,
            scroll: 0,
            scan_error: String::new(),
            error: String::new(),
            loading: true,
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
    pub fn navigate(&mut self, path: PathBuf) {
        self.clear_selection();
        self.detail_tab = 0;
        self.dir = path;
        self.tab = 0;
        self.rows.clear();
        self.offset = 0;
        self.loading = true;
        self.scan_error.clear();
        self.scan.queue(self.dir.clone());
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
        self.error.clear();
        self.scroll = 0;
        self.detail = None;
        self.selected = Some(path.clone());
        self.preview.queue((path, self.encoding));
    }
    pub fn poll(&mut self) -> bool {
        if let Some(result) = self.scan.poll() {
            self.loading = false;
            match result {
                Ok(items) => self.rows = items,
                Err(e) => self.scan_error = e.to_string(),
            }
        }
        if let Some(result) = self.preview.poll() {
            match result {
                Ok(data) => self.detail = Some(data),
                Err(e) => self.error = format!("{e:#}"),
            }
            return true;
        }
        false
    }
    pub fn capture(&mut self, path: &Path, train: bool) -> Result<()> {
        self.navigate(if train {
            self.root.clone()
        } else {
            path.parent().context("route folder")?.to_owned()
        });
        self.rows = scan(&self.root, &self.dir, train)?;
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
