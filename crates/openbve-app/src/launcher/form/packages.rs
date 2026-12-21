//! OpenBVE Package Management page (formMain.Packages.cs + OpenBveApi/Packages).
use super::*;
use std::io::{Read, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum PackageType {
    #[default]
    Route = 0,
    Train = 1,
    Other = 2,
}

impl PackageType {
    fn from_index(idx: usize) -> Self {
        match idx {
            1 => Self::Train,
            2 => Self::Other,
            _ => Self::Route,
        }
    }

    fn from_xml(s: &str) -> Self {
        match s.trim() {
            "Train" | "2" => Self::Train,
            "Other" | "3" => Self::Other,
            _ => Self::Route,
        }
    }

    fn xml_name(self) -> &'static str {
        match self {
            Self::Route => "Route",
            Self::Train => "Train",
            Self::Other => "Other",
        }
    }

    fn label(self, lang: &Language) -> &str {
        match self {
            Self::Route => tr(lang, "packages.type_route", "Route"),
            Self::Train => tr(lang, "packages.type_train", "Train"),
            Self::Other => tr(lang, "packages.type_other", "Other"),
        }
    }

    fn install_dir(self, options: &Options) -> PathBuf {
        let (key, fallback) = match self {
            Self::Route => ("routeDirectory", legacy().join("Railway")),
            Self::Train => ("trainDirectory", legacy().join("Train")),
            Self::Other => ("otherDirectory", legacy().join("Other")),
        };
        options
            .get("packages", key)
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or(fallback)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PackageInfo {
    pub guid: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub website: String,
    pub description: String,
    pub kind: PackageType,
    pub file: PathBuf,
    pub dependants: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PackageDatabase {
    pub routes: Vec<PackageInfo>,
    pub trains: Vec<PackageInfo>,
    pub other: Vec<PackageInfo>,
}

impl PackageDatabase {
    fn list(&self, kind: PackageType) -> &[PackageInfo] {
        match kind {
            PackageType::Route => &self.routes,
            PackageType::Train => &self.trains,
            PackageType::Other => &self.other,
        }
    }

    fn list_mut(&mut self, kind: PackageType) -> &mut Vec<PackageInfo> {
        match kind {
            PackageType::Route => &mut self.routes,
            PackageType::Train => &mut self.trains,
            PackageType::Other => &mut self.other,
        }
    }

    pub(super) fn load_default() -> Self {
        let primary = db_folder().join("packages.xml");
        if primary.is_file()
            && let Ok(db) = Self::load_file(&primary)
        {
            return db;
        }
        if let Some(cfg) = crate::ui::user_config() {
            let upstream = cfg.join("openBVE/Settings/PackageDatabase/packages.xml");
            if upstream.is_file()
                && let Ok(db) = Self::load_file(&upstream)
            {
                return db;
            }
        }
        Self::default()
    }

    pub(super) fn load_file(path: &Path) -> Result<Self> {
        let xml = fs::read_to_string(path)?;
        Self::parse_xml(&xml)
    }

    pub(super) fn parse_xml(xml: &str) -> Result<Self> {
        let doc = roxmltree::Document::parse(xml)?;
        let mut db = Self::default();
        for node in doc.descendants().filter(|n| n.is_element()) {
            match node.tag_name().name() {
                "InstalledRoutes" => {
                    for pkg in node
                        .children()
                        .filter(|c| c.is_element() && c.tag_name().name() == "Package")
                    {
                        db.routes.push(parse_package_node(pkg, PackageType::Route));
                    }
                }
                "InstalledTrains" => {
                    for pkg in node
                        .children()
                        .filter(|c| c.is_element() && c.tag_name().name() == "Package")
                    {
                        db.trains.push(parse_package_node(pkg, PackageType::Train));
                    }
                }
                "InstalledOther" => {
                    for pkg in node
                        .children()
                        .filter(|c| c.is_element() && c.tag_name().name() == "Package")
                    {
                        db.other.push(parse_package_node(pkg, PackageType::Other));
                    }
                }
                _ => {}
            }
        }
        Ok(db)
    }

    pub(super) fn save_to(&self, folder: &Path) -> Result<()> {
        fs::create_dir_all(folder)?;
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<openBVE>\r\n");
        write_package_list(&mut out, "InstalledRoutes", &self.routes);
        write_package_list(&mut out, "InstalledTrains", &self.trains);
        write_package_list(&mut out, "InstalledOther", &self.other);
        out.push_str("  <DatabaseVersion>2</DatabaseVersion>\r\n</openBVE>\r\n");
        fs::write(folder.join("packages.xml"), out)?;
        Ok(())
    }
}

fn db_folder() -> PathBuf {
    settings().join("PackageDatabase")
}

fn child_text(node: roxmltree::Node<'_, '_>, tag: &str) -> String {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(tag))
        .and_then(|c| c.text())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn parse_package_node(node: roxmltree::Node<'_, '_>, default_kind: PackageType) -> PackageInfo {
    let kind_str = child_text(node, "PackageType");
    let kind = if kind_str.is_empty() {
        default_kind
    } else {
        PackageType::from_xml(&kind_str)
    };
    let dependants = node
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "DependantPackages")
        .map(|list| {
            list.children()
                .filter(|c| c.is_element())
                .filter_map(|c| c.text().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let version = {
        let v = child_text(node, "PackageVersion");
        if v.is_empty() {
            child_text(node, "Version")
        } else {
            v
        }
    };
    PackageInfo {
        guid: child_text(node, "GUID"),
        name: child_text(node, "Name"),
        version,
        author: child_text(node, "Author"),
        website: child_text(node, "Website"),
        description: child_text(node, "Description").replace("\\r\\n", "\n"),
        kind,
        file: PathBuf::from(child_text(node, "PackageFile")),
        dependants,
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn write_package_xml(out: &mut String, indent: &str, p: &PackageInfo) {
    out.push_str(indent);
    out.push_str("<Package>\r\n");
    for (tag, val) in [
        ("PackageVersion", p.version.as_str()),
        ("Name", p.name.as_str()),
        ("Author", p.author.as_str()),
        ("Website", p.website.as_str()),
        ("GUID", p.guid.as_str()),
        ("PackageType", p.kind.xml_name()),
        ("Description", &p.description.replace('\n', "\\r\\n")),
    ] {
        out.push_str(indent);
        out.push_str("  <");
        out.push_str(tag);
        out.push('>');
        out.push_str(&xml_escape(val));
        out.push_str("</");
        out.push_str(tag);
        out.push_str(">\r\n");
    }
    if !p.dependants.is_empty() {
        out.push_str(indent);
        out.push_str("  <DependantPackages>\r\n");
        for dep in &p.dependants {
            out.push_str(indent);
            out.push_str("    <string>");
            out.push_str(&xml_escape(dep));
            out.push_str("</string>\r\n");
        }
        out.push_str(indent);
        out.push_str("  </DependantPackages>\r\n");
    }
    out.push_str(indent);
    out.push_str("</Package>\r\n");
}

fn write_package_list(out: &mut String, tag: &str, list: &[PackageInfo]) {
    if list.is_empty() {
        out.push_str("  <");
        out.push_str(tag);
        out.push_str(" />\r\n");
        return;
    }
    out.push_str("  <");
    out.push_str(tag);
    out.push_str(">\r\n");
    for p in list {
        write_package_xml(out, "    ", p);
    }
    out.push_str("  </");
    out.push_str(tag);
    out.push_str(">\r\n");
}

fn new_guid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.replace('\\', "/").split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn is_metadata_file(name: &str) -> bool {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "package.xml" | "package.png" | "package.rtf" | "thumbs.db"
    ) || lower.ends_with("/thumbs.db")
}

pub(super) fn read_package_archive(
    path: &Path,
) -> Result<(PackageInfo, Option<Arc<image::RgbaImage>>)> {
    let file = fs::File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut xml_text = None;
    let mut image_bytes = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let key = entry.name().replace('\\', "/").to_ascii_lowercase();
        if key == "package.xml" && xml_text.is_none() {
            let mut s = String::new();
            entry.read_to_string(&mut s)?;
            xml_text = Some(s);
        } else if key == "package.png" && image_bytes.is_none() {
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            image_bytes = Some(buf);
        }
    }
    let xml = xml_text.context("Archive does not contain package.xml")?;
    let doc = roxmltree::Document::parse(&xml)?;
    let pkg_node = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "Package")
        .context("Missing <Package> element in package.xml")?;
    let mut info = parse_package_node(pkg_node, PackageType::Route);
    info.file = path.to_owned();
    if info.guid.is_empty() {
        info.guid = new_guid();
    }
    let thumb = image_bytes
        .and_then(|bytes| image::load_from_memory(&bytes).ok())
        .map(|img| Arc::new(img.into_rgba8()));
    Ok((info, thumb))
}

pub(super) fn extract_package(
    info: &PackageInfo,
    dest_dir: &Path,
    database_dir: &Path,
) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dest_dir)?;
    let file = fs::File::open(&info.file)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut extracted = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() || is_metadata_file(entry.name()) || entry.size() == 0 {
            continue;
        }
        let Some(rel) = safe_relative(entry.name()) else {
            continue;
        };
        let target = dest_dir.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::File::create(&target)?;
        std::io::copy(&mut entry, &mut out)?;
        extracted.push(target);
    }
    let installed_dir = database_dir.join("Installed");
    fs::create_dir_all(&installed_dir)?;
    let mut manifest =
        String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ArrayOfString>\r\n");
    for p in &extracted {
        manifest.push_str("  <string>");
        manifest.push_str(&xml_escape(&p.to_string_lossy()));
        manifest.push_str("</string>\r\n");
    }
    manifest.push_str("</ArrayOfString>\r\n");
    fs::write(
        installed_dir.join(format!("{}.xml", info.guid.to_ascii_uppercase())),
        manifest,
    )?;
    Ok(extracted)
}

pub(super) fn uninstall_package(
    info: &PackageInfo,
    dest_dir: &Path,
    database_dir: &Path,
) -> Result<String> {
    let manifest = database_dir
        .join("Installed")
        .join(format!("{}.xml", info.guid.to_ascii_uppercase()));
    anyhow::ensure!(
        manifest.is_file(),
        "Missing installed file manifest for {}",
        info.name
    );
    let xml = fs::read_to_string(&manifest)?;
    let doc = roxmltree::Document::parse(&xml)?;
    let root = fs::canonicalize(dest_dir).unwrap_or_else(|_| dest_dir.to_owned());
    let mut deleted = 0usize;
    let mut errors = 0usize;
    let mut log = String::new();
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "string")
    {
        let Some(raw) = node.text().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let path = PathBuf::from(raw);
        let allowed = fs::canonicalize(&path)
            .map(|canon| canon.starts_with(&root))
            .unwrap_or(false);
        if !allowed {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                deleted += 1;
                log.push_str(&format!("{} deleted\n", path.display()));
                let mut parent = path.parent();
                while let Some(dir) = parent {
                    if dir == root {
                        break;
                    }
                    if fs::remove_dir(dir).is_err() {
                        break;
                    }
                    parent = dir.parent();
                }
            }
            Err(e) => {
                errors += 1;
                log.push_str(&format!("{}: {e}\n", path.display()));
            }
        }
    }
    let _ = fs::remove_file(&manifest);
    Ok(format!(
        "{deleted} file(s) deleted, {errors} error(s).\n\n{log}"
    ))
}

fn collect_files(root: &Path, current: &Path, out: &mut Vec<(PathBuf, String)>) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == "thumbs.db" {
                continue;
            }
            if let Ok(rel) = path.strip_prefix(root) {
                let key = rel.to_string_lossy().replace('\\', "/");
                out.push((path, key));
            }
        }
    }
    Ok(())
}

pub(super) fn create_package_archive(
    info: &PackageInfo,
    source_dir: &Path,
    output_zip: &Path,
) -> Result<Vec<String>> {
    anyhow::ensure!(source_dir.is_dir(), "Select a valid source folder.");
    anyhow::ensure!(!info.name.trim().is_empty(), "Please enter a package name.");
    anyhow::ensure!(
        !info.author.trim().is_empty(),
        "Please enter a package author."
    );
    let parts: Vec<&str> = info.version.trim().split('.').collect();
    anyhow::ensure!(
        (2..=4).contains(&parts.len()) && parts.iter().all(|p| p.parse::<u32>().is_ok()),
        "Enter a valid version such as 1.0.0."
    );
    let mut files = Vec::new();
    collect_files(source_dir, source_dir, &mut files)?;
    anyhow::ensure!(
        !files.is_empty(),
        "No files were found in the source folder."
    );
    if let Some(parent) = output_zip.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let file = fs::File::create(output_zip)?;
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut added = Vec::new();
    for (abs, rel) in files {
        if fs::metadata(&abs)?.len() == 0 {
            continue;
        }
        writer.start_file(&rel, opts)?;
        let mut src = fs::File::open(&abs)?;
        std::io::copy(&mut src, &mut writer)?;
        added.push(rel);
    }
    let mut pkg_xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<openBVE>\r\n");
    write_package_xml(&mut pkg_xml, "  ", info);
    pkg_xml.push_str("</openBVE>\r\n");
    writer.start_file("Package.xml", opts)?;
    writer.write_all(pkg_xml.as_bytes())?;
    writer.finish()?;
    Ok(added)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PkgAction {
    TypeCombo,
    Row(usize),
    StartInstall,
    StartCreate,
    Uninstall,
    PickArchive,
    ConfirmInstall,
    CreateType,
    PickCreateSource,
    PickCreateSave,
    CreateField(usize),
    ConfirmCreate,
    Cancel,
    Finish,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PkgView {
    List,
    Install,
    Create,
    Result,
}

pub(super) struct CreateForm {
    pub kind: PackageType,
    pub fields: [String; 7], // 0:source, 1:save, 2:name, 3:version, 4:author, 5:website, 6:description
    pub active: Option<usize>,
    pub edit: Option<location::Address>,
    pub metrics: [location::LineMetrics; 7],
}

impl Default for CreateForm {
    fn default() -> Self {
        Self {
            kind: PackageType::Route,
            fields: [
                String::new(),
                String::new(),
                String::new(),
                "1.0.0".to_owned(),
                String::new(),
                String::new(),
                String::new(),
            ],
            active: None,
            edit: None,
            metrics: std::array::from_fn(|_| ([0; 4], Vec::new(), 0)),
        }
    }
}

pub(super) struct PackageManager {
    pub db: PackageDatabase,
    pub filter: PackageType,
    pub selected: Option<usize>,
    pub scroll: usize,
    pub view: PkgView,
    pub pending: Option<(PackageInfo, Option<Arc<image::RgbaImage>>)>,
    pub desc_box: text::SelectableText,
    pub result_title: String,
    pub result_subtitle: String,
    pub result_log: String,
    pub result_box: text::SelectableText,
    pub create: CreateForm,
}

impl Default for PackageManager {
    fn default() -> Self {
        Self {
            db: PackageDatabase::load_default(),
            filter: PackageType::Route,
            selected: None,
            scroll: 0,
            view: PkgView::List,
            pending: None,
            desc_box: text::SelectableText::default(),
            result_title: String::new(),
            result_subtitle: String::new(),
            result_log: String::new(),
            result_box: text::SelectableText::default(),
            create: CreateForm::default(),
        }
    }
}

impl PackageManager {
    pub(super) fn reload(&mut self) {
        self.db = PackageDatabase::load_default();
        self.selected = None;
        self.scroll = 0;
    }

    pub(super) fn current_list(&self) -> &[PackageInfo] {
        self.db.list(self.filter)
    }

    pub(super) fn commit_create_field(&mut self) {
        if let (Some(idx), Some(edit)) = (self.create.active.take(), self.create.edit.take()) {
            self.create.fields[idx] = edit.text;
        }
    }

    pub(super) fn click_create_field(&mut self, idx: usize, px: i32, double: bool, shift: bool) {
        if self.create.active == Some(idx)
            && let Some(edit) = &mut self.create.edit
        {
            edit.click_existing(px, double, shift);
            return;
        }
        self.commit_create_field();
        let (rect, stops, scroll) = &self.create.metrics[idx];
        let mut edit = location::Address::new(
            self.create.fields[idx].clone(),
            stops.clone(),
            *scroll,
            *rect,
        );
        edit.begin_unfocused_click(px, double);
        self.create.active = Some(idx);
        self.create.edit = Some(edit);
    }

    pub(super) fn right_click_create_field(
        &mut self,
        idx: usize,
        pointer: [i32; 2],
    ) -> text::ContextMenu {
        if self.create.active != Some(idx) || self.create.edit.is_none() {
            self.commit_create_field();
            let (rect, stops, scroll) = &self.create.metrics[idx];
            let edit = location::Address::new(
                self.create.fields[idx].clone(),
                stops.clone(),
                *scroll,
                *rect,
            );
            self.create.active = Some(idx);
            self.create.edit = Some(edit);
        } else if let Some(edit) = &mut self.create.edit {
            edit.stop_drag();
        }
        let (has_sel, has_text) = self.create.edit.as_ref().map_or((false, false), |e| {
            (!e.selection().is_empty(), !e.text.is_empty())
        });
        text::ContextMenu::editable(has_sel, has_text, pointer)
    }

    pub(super) fn active_ime_rect(&self) -> Option<Rect> {
        let idx = self.create.active?;
        self.create.edit.as_ref()?;
        Some(self.create.metrics[idx].0)
    }

    pub(super) fn load_archive(&mut self, path: &Path, lang: &Language) -> Result<()> {
        match read_package_archive(path) {
            Ok((info, img)) => {
                self.pending = Some((info, img));
                self.desc_box.reset();
                Ok(())
            }
            Err(_) => anyhow::bail!(
                "{}",
                tr(
                    lang,
                    "packages.install_invalid",
                    "This file does not appear to be a valid OpenBVE package.",
                )
            ),
        }
    }

    pub(super) fn perform_install(&mut self, options: &Options, lang: &Language) {
        let Some((info, _)) = self.pending.clone() else {
            return;
        };
        let dest = info.kind.install_dir(options);
        let db_dir = db_folder();
        match extract_package(&info, &dest, &db_dir) {
            Ok(files) => {
                let list = self.db.list_mut(info.kind);
                list.retain(|p| !p.guid.eq_ignore_ascii_case(&info.guid));
                list.push(info);
                let _ = self.db.save_to(&db_dir);
                self.result_title = tr(
                    lang,
                    "packages.install_success_header",
                    "Installation Successful",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.install_success",
                    "Package installation was successful.",
                )
                .to_owned();
                self.result_log = files
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            Err(e) => {
                self.result_title = tr(
                    lang,
                    "packages.install_failure_header",
                    "Package Installation Failed",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.install_failure",
                    "Unfortunately, package installation failed.",
                )
                .to_owned();
                self.result_log = format!("{e:#}");
            }
        }
        self.result_box.reset();
        self.view = PkgView::Result;
    }

    pub(super) fn perform_uninstall(&mut self, options: &Options, lang: &Language) -> Result<()> {
        let Some(idx) = self.selected else {
            anyhow::bail!(
                "{}",
                tr(lang, "packages.selection_none", "No package selected.")
            );
        };
        let Some(info) = self.current_list().get(idx).cloned() else {
            return Ok(());
        };
        let dest = info.kind.install_dir(options);
        let db_dir = db_folder();
        match uninstall_package(&info, &dest, &db_dir) {
            Ok(log) => {
                self.db
                    .list_mut(info.kind)
                    .retain(|p| !p.guid.eq_ignore_ascii_case(&info.guid));
                let _ = self.db.save_to(&db_dir);
                self.selected = None;
                self.result_title = tr(
                    lang,
                    "packages.uninstall_success_header",
                    "Uninstallation Successful",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.uninstall_success",
                    "Uninstallation of this package was successful.",
                )
                .to_owned();
                self.result_log = log;
            }
            Err(e) => {
                self.result_title = tr(
                    lang,
                    "packages.uninstall_failure_header",
                    "Uninstallation Failed",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.uninstall_failure",
                    "Unfortunately, uninstallation of this package failed.",
                )
                .to_owned();
                self.result_log = format!("{e:#}");
            }
        }
        self.result_box.reset();
        self.view = PkgView::Result;
        Ok(())
    }

    pub(super) fn perform_create(&mut self, lang: &Language) {
        self.commit_create_field();
        let source = PathBuf::from(self.create.fields[0].trim().trim_matches('"'));
        let output = PathBuf::from(self.create.fields[1].trim().trim_matches('"'));
        let info = PackageInfo {
            guid: new_guid(),
            name: self.create.fields[2].trim().to_owned(),
            version: self.create.fields[3].trim().to_owned(),
            author: self.create.fields[4].trim().to_owned(),
            website: self.create.fields[5].trim().to_owned(),
            description: self.create.fields[6].trim().to_owned(),
            kind: self.create.kind,
            file: output.clone(),
            dependants: Vec::new(),
        };
        match create_package_archive(&info, &source, &output) {
            Ok(files) => {
                self.result_title = tr(
                    lang,
                    "packages.creation_success_header",
                    "Package Creation Successful",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.creation_success",
                    "Package creation was successful.",
                )
                .to_owned();
                self.result_log = format!(
                    "{}\nGUID: {}\n\n{}",
                    output.display(),
                    info.guid,
                    files.join("\n")
                );
            }
            Err(e) => {
                self.result_title = tr(
                    lang,
                    "packages.creation_failure_header",
                    "Package Creation Failed",
                )
                .to_owned();
                self.result_subtitle = tr(
                    lang,
                    "packages.creation_failure",
                    "Unfortunately, creation of your package failed.",
                )
                .to_owned();
                self.result_log = format!("{e:#}");
            }
        }
        self.result_box.reset();
        self.view = PkgView::Result;
    }
}

impl Form {
    pub(super) fn packages_page(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let x = 168;
        let width = (w - 176).max(200);
        match self.packages.view {
            PkgView::List => self.packages_list_view(ui, x, width, h),
            PkgView::Install => self.packages_install_view(ui, x, width, h),
            PkgView::Create => self.packages_create_view(ui, x, width, h),
            PkgView::Result => self.packages_result_view(ui, x, width, h),
        }
    }

    fn packages_list_view(&mut self, ui: &mut Ui, x: i32, width: i32, h: i32) {
        let lang = &self.lang;
        // Exact OpenBVE formMain.Designer.cs panelPackageList layout.
        ui.rect([x, 42, width, 24], 0xb8b8b8);
        label(
            ui,
            [x + 6, 42, width - 12, 24],
            tr(lang, "packages.list", "Installed Packages"),
            false,
            WHITE,
        );
        label(
            ui,
            [x, 74, width, 18],
            tr(
                lang,
                "packages.list_type",
                "Select the type of packages you wish to view:",
            ),
            false,
            INK,
        );
        let combo = [x, 96, 221, 22];
        ui.rect(combo, WHITE);
        ui.border(
            combo,
            if contains(combo, self.widgets.pointer) {
                SELECT
            } else {
                EDGE
            },
        );
        label(
            ui,
            [combo[0] + 6, combo[1], combo[2] - 24, combo[3]],
            self.packages.filter.label(lang),
            false,
            INK,
        );
        label(
            ui,
            [combo[0] + combo[2] - 18, combo[1], 16, combo[3]],
            "▾",
            false,
            INK,
        );
        self.widgets.hit(combo, Hit::Package(PkgAction::TypeCombo));

        let table_top = 124;
        let btn_y = h - 38;
        let table_h = (btn_y - table_top - 10).max(80);
        let table = [x, table_top, width, table_h];
        ui.rect(table, FACE);
        ui.border(table, INK);
        let header = [x + 1, table_top + 1, width - 2, 22];
        ui.rect(header, WHITE);
        ui.rect([x + 1, table_top + 23, width - 2, 1], EDGE);
        let cols = [0, 26, 48, 72, 100].map(|p| x + 1 + (width - 2) * p / 100);
        for (i, (key, fallback)) in [
            ("packages.list_name", "Name"),
            ("packages.list_version", "Version"),
            ("packages.list_author", "Author"),
            ("packages.list_website", "Website"),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                ui.rect([cols[i], table_top + 1, 1, 22], EDGE);
            }
            label(
                ui,
                [cols[i] + 5, table_top + 1, cols[i + 1] - cols[i] - 8, 22],
                tr(lang, key, fallback),
                false,
                INK,
            );
        }
        let rows_top = table_top + 24;
        let visible = ((table_h - 26) / 21).max(1) as usize;
        let items = self.packages.current_list();
        let max_scroll = items.len().saturating_sub(visible);
        let scroll = self.packages.scroll.min(max_scroll);
        for (row_idx, (idx, pkg)) in items
            .iter()
            .enumerate()
            .skip(scroll)
            .take(visible)
            .enumerate()
        {
            let row = [x + 1, rows_top + row_idx as i32 * 21, width - 2, 21];
            let picked = self.packages.selected == Some(idx);
            ui.rect(row, if picked { SELECT } else { WHITE });
            ui.rect([x + 1, row[1] + 20, width - 2, 1], 0xe2e2e2);
            for (c, val) in [
                pkg.name.as_str(),
                pkg.version.as_str(),
                pkg.author.as_str(),
                pkg.website.as_str(),
            ]
            .into_iter()
            .enumerate()
            {
                label(
                    ui,
                    [cols[c] + 5, row[1], cols[c + 1] - cols[c] - 8, 20],
                    val,
                    false,
                    if picked { WHITE } else { INK },
                );
            }
            self.widgets.hit(row, Hit::Package(PkgAction::Row(idx)));
        }

        let btn_w = 144;
        self.widgets.button(
            ui,
            [x, btn_y, btn_w, 26],
            Hit::Package(PkgAction::StartInstall),
            tr(lang, "packages.install_button", "Install Package"),
            true,
        );
        self.widgets.button(
            ui,
            [x + (width - btn_w) / 2, btn_y, btn_w, 26],
            Hit::Package(PkgAction::StartCreate),
            tr(lang, "packages.creation_button", "Create Package"),
            true,
        );
        self.widgets.button(
            ui,
            [x + width - btn_w, btn_y, btn_w, 26],
            Hit::Package(PkgAction::Uninstall),
            tr(lang, "packages.uninstall_button", "Uninstall Package"),
            true,
        );

        if self.popup == Some(Hit::Package(PkgAction::TypeCombo)) {
            for (n, kind) in [PackageType::Route, PackageType::Train, PackageType::Other]
                .into_iter()
                .enumerate()
            {
                let row = [combo[0], combo[1] + combo[3] + n as i32 * 21, combo[2], 21];
                let hot = contains(row, self.widgets.pointer) || kind == self.packages.filter;
                ui.rect(row, if hot { SELECT } else { WHITE });
                label(
                    ui,
                    [row[0] + 6, row[1], row[2] - 10, 21],
                    kind.label(lang),
                    false,
                    if hot { WHITE } else { INK },
                );
                self.widgets.hit(row, Hit::Choice(n));
            }
            ui.border([combo[0], combo[1] + combo[3], combo[2], 63], EDGE);
        }
    }

    fn packages_install_view(&mut self, ui: &mut Ui, x: i32, width: i32, h: i32) {
        let lang = &self.lang;
        bar(
            ui,
            [x, 42, width, 24],
            tr(lang, "packages.install_header", "Install a Package"),
        );
        self.widgets.button(
            ui,
            [x, 76, 170, 26],
            Hit::Package(PkgAction::PickArchive),
            tr(lang, "packages.install_select", "Select Package..."),
            true,
        );
        let file_label = self
            .packages
            .pending
            .as_ref()
            .map(|(p, _)| location::display(&p.file))
            .unwrap_or_else(|| {
                tr(lang, "packages.selection_none", "No package selected.").to_owned()
            });
        label(ui, [x + 180, 76, width - 180, 26], &file_label, false, INK);

        let img_rect = [x, 114, 160, 160];
        sunken(ui, img_rect);
        if let Some((_, Some(img))) = &self.packages.pending {
            ui.rgba(img, [x + 4, 118, 152, 152]);
            self.widgets.hit(img_rect, Hit::PackageImage);
        } else {
            ui.image(&menu("package"), [x + 48, 162, 64, 64]);
        }

        let rx = x + 172;
        let rw = (width - 172).max(160);
        let (name, version, author, website, kind_str, desc) =
            if let Some((p, _)) = &self.packages.pending {
                (
                    p.name.clone(),
                    p.version.clone(),
                    p.author.clone(),
                    if p.website.is_empty() {
                        tr(
                            lang,
                            "packages.selection_none_website",
                            "No website provided.",
                        )
                        .to_owned()
                    } else {
                        p.website.clone()
                    },
                    p.kind.label(lang).to_owned(),
                    p.description.clone(),
                )
            } else {
                let none = tr(lang, "packages.selection_none", "No package selected.").to_owned();
                (
                    none.clone(),
                    String::new(),
                    none,
                    String::new(),
                    String::new(),
                    String::new(),
                )
            };
        for (i, (k, fb, val)) in [
            ("packages.install_name", "Package Name:", name),
            ("packages.install_version", "Package Version:", version),
            ("packages.install_author", "Package Author:", author),
            ("packages.install_website", "Package Website:", website),
            ("packages.list_packagetype", "Type:", kind_str),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 114 + i as i32 * 26;
            label(ui, [rx, y, 130, 22], tr(lang, k, fb), true, INK);
            label(ui, [rx + 134, y, rw - 134, 22], &val, false, INK);
        }

        label(
            ui,
            [x, 286, width, 20],
            tr(lang, "packages.install_description", "Package Description:"),
            true,
            INK,
        );
        let btn_y = h - 38;
        let desc_rect = [x, 310, width, (btn_y - 320).max(80)];
        let pointer = self.widgets.pointer;
        self.packages
            .desc_box
            .draw(ui, desc_rect, &desc, pointer, text::TextBoxStyle::INFO);

        self.widgets.button(
            ui,
            [x, btn_y, 136, 26],
            Hit::Package(PkgAction::Cancel),
            pages::term(lang, "cancel"),
            true,
        );
        self.widgets.button(
            ui,
            [x + width - 136, btn_y, 136, 26],
            Hit::Package(PkgAction::ConfirmInstall),
            tr(lang, "packages.install", "Install"),
            self.packages.pending.is_some(),
        );
    }

    fn packages_create_view(&mut self, ui: &mut Ui, x: i32, width: i32, h: i32) {
        let lang = &self.lang;
        bar(
            ui,
            [x, 42, width, 24],
            tr(lang, "packages.creation_header", "Create a Package"),
        );
        label(
            ui,
            [x, 76, 175, 22],
            tr(
                lang,
                "packages.type_select",
                "Please select the package type:",
            ),
            false,
            INK,
        );
        let combo = [x + 180, 76, 200, 22];
        ui.rect(combo, WHITE);
        ui.border(combo, EDGE);
        label(
            ui,
            [combo[0] + 6, combo[1], combo[2] - 24, combo[3]],
            self.packages.create.kind.label(lang),
            false,
            INK,
        );
        label(
            ui,
            [combo[0] + combo[2] - 18, combo[1], 16, combo[3]],
            "▾",
            false,
            INK,
        );
        self.widgets.hit(combo, Hit::Package(PkgAction::CreateType));

        let field_w = (width - 285).max(160);
        let rows = [
            (
                "packages.creation_additems",
                "Source folder:",
                Some(("folder", PkgAction::PickCreateSource)),
            ),
            (
                "packages.creation_saveas_label",
                "Save package as:",
                Some(("packages.creation_saveas_button", PkgAction::PickCreateSave)),
            ),
            ("packages.install_name", "Package Name:", None),
            ("packages.install_version", "Package Version:", None),
            ("packages.install_author", "Package Author:", None),
            ("packages.install_website", "Package Website:", None),
            ("packages.install_description", "Package Description:", None),
        ];
        for (idx, (key, fb, btn)) in rows.into_iter().enumerate() {
            let y = 110 + idx as i32 * 34;
            label(ui, [x, y, 175, 24], tr(lang, key, fb), false, INK);
            let rect = [
                x + 180,
                y,
                if btn.is_some() { field_w } else { width - 180 },
                24,
            ];
            sunken(ui, rect);
            self.packages.create.metrics[idx].0 = rect;
            if self.packages.create.active == Some(idx)
                && let Some(edit) = &mut self.packages.create.edit
            {
                let m = &mut self.packages.create.metrics[idx];
                edit.draw_in(ui, rect, &mut m.1, &mut m.2);
            } else {
                let text = self.packages.create.fields[idx].clone();
                let m = &mut self.packages.create.metrics[idx];
                location::draw_static_line(ui, rect, &text, &mut m.1, &mut m.2);
            }
            self.widgets
                .hit(rect, Hit::Package(PkgAction::CreateField(idx)));
            if let Some((btn_key, action)) = btn {
                let caption = if btn_key == "folder" {
                    pages::term(lang, "folder")
                } else {
                    tr(lang, btn_key, "Save As...")
                };
                self.widgets.button(
                    ui,
                    [x + 180 + field_w + 8, y, 96, 24],
                    Hit::Package(action),
                    caption,
                    true,
                );
            }
        }

        let btn_y = h - 38;
        self.widgets.button(
            ui,
            [x, btn_y, 136, 26],
            Hit::Package(PkgAction::Cancel),
            pages::term(lang, "cancel"),
            true,
        );
        self.widgets.button(
            ui,
            [x + width - 144, btn_y, 144, 26],
            Hit::Package(PkgAction::ConfirmCreate),
            tr(lang, "packages.creation_button", "Create Package"),
            true,
        );

        if self.popup == Some(Hit::Package(PkgAction::CreateType)) {
            for (n, kind) in [PackageType::Route, PackageType::Train, PackageType::Other]
                .into_iter()
                .enumerate()
            {
                let row = [combo[0], combo[1] + combo[3] + n as i32 * 21, combo[2], 21];
                let hot = contains(row, self.widgets.pointer) || kind == self.packages.create.kind;
                ui.rect(row, if hot { SELECT } else { WHITE });
                label(
                    ui,
                    [row[0] + 6, row[1], row[2] - 10, 21],
                    kind.label(lang),
                    false,
                    if hot { WHITE } else { INK },
                );
                self.widgets.hit(row, Hit::Choice(n));
            }
            ui.border([combo[0], combo[1] + combo[3], combo[2], 63], EDGE);
        }
    }

    fn packages_result_view(&mut self, ui: &mut Ui, x: i32, width: i32, h: i32) {
        let lang = &self.lang;
        bar(ui, [x, 42, width, 24], &self.packages.result_title);
        label(
            ui,
            [x, 74, width, 22],
            &self.packages.result_subtitle,
            true,
            INK,
        );
        let btn_y = h - 38;
        let log_rect = [x, 104, width, (btn_y - 116).max(100)];
        let pointer = self.widgets.pointer;
        let log_text = self.packages.result_log.clone();
        self.packages
            .result_box
            .draw(ui, log_rect, &log_text, pointer, text::TextBoxStyle::INFO);
        self.widgets.button(
            ui,
            [x + width - 136, btn_y, 136, 26],
            Hit::Package(PkgAction::Finish),
            tr(lang, "about.close", "Close"),
            true,
        );
    }

    pub(super) fn package_action(
        &mut self,
        action: PkgAction,
        double: bool,
        shift: bool,
    ) -> Result<()> {
        match action {
            PkgAction::TypeCombo | PkgAction::CreateType => {
                self.popup = Some(Hit::Package(action));
            }
            PkgAction::Row(idx) => {
                self.packages.selected = Some(idx);
            }
            PkgAction::StartInstall => {
                self.packages.pending = None;
                self.packages.view = PkgView::Install;
            }
            PkgAction::StartCreate => {
                self.packages.create = CreateForm::default();
                self.packages.view = PkgView::Create;
            }
            PkgAction::Uninstall => {
                let lang = self.lang.clone();
                let options = self.options.clone();
                self.packages.perform_uninstall(&options, &lang)?;
            }
            PkgAction::PickArchive => self.spawn_package_open_dialog(),
            PkgAction::ConfirmInstall => {
                let lang = self.lang.clone();
                let options = self.options.clone();
                self.packages.perform_install(&options, &lang);
            }
            PkgAction::PickCreateSource => self.spawn_create_source_dialog(),
            PkgAction::PickCreateSave => self.spawn_create_save_dialog(),
            PkgAction::CreateField(idx) => {
                let px = self.widgets.pointer[0];
                self.packages.click_create_field(idx, px, double, shift);
            }
            PkgAction::ConfirmCreate => {
                let lang = self.lang.clone();
                self.packages.perform_create(&lang);
            }
            PkgAction::Cancel => {
                self.packages.commit_create_field();
                self.packages.view = PkgView::List;
            }
            PkgAction::Finish => {
                self.packages.reload();
                self.packages.view = PkgView::List;
            }
        }
        Ok(())
    }

    pub(super) fn choose_package_type(&mut self, action: PkgAction, idx: usize) {
        let kind = PackageType::from_index(idx);
        match action {
            PkgAction::TypeCombo => {
                self.packages.filter = kind;
                self.packages.selected = None;
                self.packages.scroll = 0;
            }
            PkgAction::CreateType => {
                self.packages.create.kind = kind;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_database_roundtrip_and_zip_install_uninstall() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("src_route");
        fs::create_dir_all(src.join("Route"))?;
        fs::write(src.join("Route/TestLine.csv"), "With Track\n0,.Curve 0\n")?;
        let zip_path = temp.path().join("test_pkg.zip");
        let pkg = PackageInfo {
            guid: "11111111-2222-4333-8444-555555555555".into(),
            name: "Tuen Ma Test".into(),
            version: "1.2.0".into(),
            author: "ModernBVE".into(),
            website: "https://example.invalid".into(),
            description: "Line 1\nLine 2".into(),
            kind: PackageType::Route,
            file: zip_path.clone(),
            dependants: vec![],
        };
        let added = create_package_archive(&pkg, &src, &zip_path)?;
        assert_eq!(added, vec!["Route/TestLine.csv"]);

        let (read_back, img) = read_package_archive(&zip_path)?;
        assert!(img.is_none());
        assert_eq!(read_back.name, "Tuen Ma Test");
        assert_eq!(read_back.version, "1.2.0");
        assert_eq!(read_back.author, "ModernBVE");
        assert_eq!(read_back.description, "Line 1\nLine 2");

        let install_dir = temp.path().join("Railway");
        let db_dir = temp.path().join("PackageDatabase");
        let extracted = extract_package(&read_back, &install_dir, &db_dir)?;
        assert_eq!(extracted.len(), 1);
        assert!(install_dir.join("Route/TestLine.csv").is_file());

        let mut db = PackageDatabase::default();
        db.routes.push(read_back.clone());
        db.save_to(&db_dir)?;
        let loaded = PackageDatabase::load_file(&db_dir.join("packages.xml"))?;
        assert_eq!(loaded.routes.len(), 1);
        assert_eq!(loaded.routes[0].name, "Tuen Ma Test");

        let log = uninstall_package(&read_back, &install_dir, &db_dir)?;
        assert!(log.contains("1 file(s) deleted"));
        assert!(!install_dir.join("Route/TestLine.csv").exists());
        Ok(())
    }
}
