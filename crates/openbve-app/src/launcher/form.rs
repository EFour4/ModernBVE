//! Classic launcher. Geometry, colours and anchors follow
//! OpenBVE/UserInterface/formMain.Designer.cs:633–735, 1069–1133,
//! 1243–1263, 1593–1638, 3685–3799, 4263–4279 and 4481–4867.
use super::Action;
use crate::ui::{Ui, asset, gamepads, settings};
use anyhow::{Context, Result};
use openbve_formats::interface::{Controls, Illustrations, Language, Options};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};
use winit::keyboard::KeyCode;
mod about;
mod browser;
mod controls;
mod location;
mod packages;
mod pages;
mod start;
#[cfg(test)]
mod tests;
mod text;
mod updates;
pub(crate) use about::{ABOUT_DEFAULT, ABOUT_MINIMUM, AboutView};
use browser::{Browser, ENCODINGS, RECENT};
use controls::{EditAction, Editor};
use packages::{PackageManager, PkgAction, PkgView};
use pages::Setting;

type Rect = [i32; 4];
const WHITE: u32 = 0xffffff;
const INK: u32 = 0x000000;
const EDGE: u32 = 0xa0a0a0;
const FACE: u32 = 0xf0f0f0;
const SELECT: u32 = 0x0078d7;
const BAR: u32 = 0x6b8299;
const ROW: i32 = 17;
const MODES: [&str; 3] = ["Normal", "Arcade", "Developer"];
const SECTIONS: [(&str, &str, u32, u32); 5] = [
    ("start", "Start new game", 0x3689b3, 0xe5e5ff),
    ("review", "Review last game", 0xb33636, 0xfff3f3),
    ("controls", "Customize controls", 0xb38936, 0xfff7e6),
    ("options", "Options", 0x7a993d, 0xf3fff3),
    ("packages", "Packages", 0xa9a9a9, 0xdcdcdc),
];

fn legacy() -> PathBuf {
    std::env::var_os("MODERNBVE_CONTENT")
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            crate::ui::user_config()
                .map(|p| p.join("openBVE").join("LegacyContent"))
                .filter(|p| p.is_dir())
        })
        .unwrap_or_else(|| crate::ui::install_dir().join("LegacyContent"))
}
fn menu(name: &str) -> PathBuf {
    asset().join("Menu").join(format!("{name}.png"))
}
fn contains([x, y, w, h]: Rect, [a, b]: [i32; 2]) -> bool {
    a >= x && a < x + w && b >= y && b < y + h
}
fn tr<'a>(lang: &'a Language, key: &str, fallback: &'a str) -> &'a str {
    lang.get(key).filter(|s| !s.is_empty()).unwrap_or(fallback)
}
fn label(ui: &mut Ui, rect: Rect, text: &str, bold: bool, color: u32) {
    let [x, y, w, h] = rect;
    ui.push(rect);
    let size = if ui.width(text, 12, bold) > w { 11 } else { 12 };
    ui.text(x, y + (h - size) / 2, text, size, bold, color);
    ui.pop();
}
fn bar(ui: &mut Ui, [x, y, w, h]: Rect, text: &str) {
    ui.rect([x, y, w, h], BAR);
    label(ui, [x + 4, y, w - 8, h], text, false, WHITE);
}
fn bevel(ui: &mut Ui, [x, y, w, h]: Rect, light: u32, dark: u32) {
    ui.rect([x, y, w - 1, 1], light);
    ui.rect([x, y + 1, 1, h - 2], light);
    ui.rect([x + w - 1, y, 1, h], dark);
    ui.rect([x, y + h - 1, w - 1, 1], dark);
}
fn sunken(ui: &mut Ui, r: Rect) {
    let [x, y, w, h] = r;
    ui.rect(r, WHITE);
    bevel(ui, r, EDGE, WHITE);
    bevel(ui, [x + 1, y + 1, w - 2, h - 2], 0x696969, FACE);
}
fn column_headers(ui: &mut Ui, r: Rect) {
    let [x, y, w, _] = r;
    sunken(ui, r);
    let header = [x + 2, y + 2, w - 4, 22];
    ui.rect(header, FACE);
    bevel(ui, header, WHITE, EDGE);
}
fn column_end(ui: &mut Ui, x: i32, y: i32) {
    ui.rect([x, y + 3, 1, 19], EDGE);
    ui.rect([x + 1, y + 3, 1, 19], WHITE);
}
fn group(ui: &mut Ui, [x, y, w, h]: Rect, title: &str, bg: u32) {
    ui.border([x + 1, y + 8, w - 1, h - 8], WHITE);
    ui.border([x, y + 7, w - 1, h - 8], EDGE);
    let width = (ui.width(title, 12, false) + 8).min(w - 18);
    ui.rect([x + 8, y, width, 16], bg);
    label(ui, [x + 12, y, width - 4, 16], title, false, INK);
}

pub(crate) const IMAGE_DEFAULT: [u32; 2] = [960, 600];
pub(crate) const IMAGE_MINIMUM: [u32; 2] = [320, 240];

#[derive(Clone)]
pub(crate) struct ImagePopup {
    pub image: Arc<image::RgbaImage>,
    pub title: String,
    pub generation: u64,
}

/// Match OpenBVE `FormImage.formImage_Paint` (formImage.cs:165-186):
/// vertical control-to-dark-control gradient background and centered aspect-preserving image.
pub(crate) fn draw_image_popup(ui: &mut Ui, image: &Arc<image::RgbaImage>, w: i32, h: i32) {
    let bands = 64.min(h.max(1));
    for i in 0..bands {
        let y0 = i * h / bands;
        let y1 = (i + 1) * h / bands;
        let ch = (0xf0 - (0x50 * i) / (bands - 1).max(1)) as u32;
        let color = (ch << 16) | (ch << 8) | ch;
        ui.rect([0, y0, w, (y1 - y0).max(1)], color);
    }
    let bw = image.width().max(1) as f32;
    let bh = image.height().max(1) as f32;
    let aw = w.max(1) as f32;
    let ah = h.max(1) as f32;
    let ar = aw / ah;
    let br = bw / bh;
    let (dw, dh) = if ar > br {
        ((ah * br).round() as i32, h)
    } else {
        (w, (aw / br).round() as i32)
    };
    let dx = (w - dw) / 2;
    let dy = (h - dh) / 2;
    ui.rgba(image, [dx, dy, dw.max(1), dh.max(1)]);
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Link(about::Link),
    Update(updates::Button),
    Page(usize),
    Close,
    Start,
    Mode,
    UseDefault,
    Browser(usize, usize),
    Encoding(usize, usize),
    Item(usize, usize),
    Detail(usize, usize),
    ImagePreview(usize),
    PackageImage,
    Info(usize),
    Context(text::ContextAction),
    Location(usize),
    History(usize),
    Signals,
    RouteHeading,
    RouteRegion,
    Reverse,
    Root(usize),
    Scroll(usize, i32),
    Map,
    Zoom(i32),
    Edit(EditAction),
    Setting(usize),
    FolderText(usize),
    Package(PkgAction),
    OptionsTab(usize),
    Preset(usize),
    AutoDetect,
    Apply,
    Adjust(usize, i32),
    Slide(usize, i32, i32),
    Plugin(usize),
    EnablePlugin,
    ConfigPlugin,
    Choice(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ContextTarget {
    Address(usize),
    Info(usize),
    OptionFolder(usize),
    PackageField(usize),
}

enum DialogResult {
    OptionFolder(usize, Result<Option<PathBuf>>),
    PackageOpen(Result<Option<PathBuf>>),
    PackageCreateSource(Result<Option<PathBuf>>),
    PackageCreateSave(Result<Option<PathBuf>>),
}
struct Widgets {
    active_page: usize,
    hits: Vec<(Rect, Hit)>,
    pointer: [i32; 2],
}
impl Widgets {
    fn hit(&mut self, r: Rect, id: Hit) {
        self.hits.push((r, id));
    }
    fn hovered(&self) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| contains(*r, self.pointer))
            .map(|(_, id)| *id)
    }
    fn button(&mut self, ui: &mut Ui, r: Rect, id: Hit, text: &str, enabled: bool) {
        let [x, y, w, h] = r;
        let hot = enabled && contains(r, self.pointer);
        let selected = matches!(id,Hit::Page(i) if i==self.active_page);
        let fill = match id {
            Hit::Page(_) if selected => WHITE,
            _ if hot => 0xe5f1fb,
            Hit::Page(_) => 0xd3d3d3,
            _ => FACE,
        };
        if matches!(id, Hit::Choice(_)) {
            // The rows of an open dropdown share one continuous background.
            ui.rect(r, fill);
            ui.border(r, if hot { SELECT } else { EDGE });
        } else {
            let edge = if hot || id == Hit::Start && enabled {
                SELECT
            } else if selected {
                0x696969
            } else {
                EDGE
            };
            ui.rounded_button(r, fill, edge);
        }
        let pad = ((w - ui.width(text, 12, false)) / 2).max(2);
        label(
            ui,
            [x + pad, y, w - pad, h],
            text,
            false,
            if enabled { INK } else { 0x888888 },
        );
        if enabled {
            self.hit(r, id);
        }
    }
    fn tabs(
        &mut self,
        ui: &mut Ui,
        [x, y, w, h]: Rect,
        tabs: &[&str],
        current: usize,
        action: impl Fn(usize) -> Hit,
    ) {
        ui.rect([x, y + 22, w, h - 22], WHITE);
        bevel(ui, [x, y + 22, w, h - 22], WHITE, EDGE);
        let compact = tabs
            .iter()
            .map(|s| ui.width(s, 12, false) + 12)
            .sum::<i32>()
            > w;
        let (font, padding) = if compact { (11, 6) } else { (12, 12) };
        let total = tabs
            .iter()
            .map(|s| ui.width(s, font, false) + padding)
            .sum::<i32>()
            .max(w);
        let mut left = x;
        for (i, s) in tabs.iter().enumerate() {
            let width = ((ui.width(s, font, false) + padding) * w / total)
                .max(18)
                .min(x + w - left);
            let r = if current == i {
                [left, y, width, 23]
            } else {
                [left, y + 2, width, 21]
            };
            let hot = contains(r, self.pointer);
            ui.rect(
                r,
                if current == i {
                    WHITE
                } else if hot {
                    0xdbeeff
                } else {
                    FACE
                },
            );
            bevel(ui, r, WHITE, EDGE);
            if current == i {
                ui.rect([left + 1, y + 22, width - 2, 1], WHITE);
            }
            ui.push(r);
            ui.text(
                left + padding / 2,
                r[1] + (r[3] - font) / 2 - 1,
                s,
                font,
                false,
                INK,
            );
            ui.pop();
            self.hit(r, action(i));
            left += width;
        }
    }
}

pub struct Form {
    pub about: bool,
    pub about_focus: bool,
    pub(crate) image_popup: Option<ImagePopup>,
    pub(crate) image_popup_focus: bool,
    image_generation: u64,
    pub(super) updates: crate::update::Updater,
    pub graphics: String,
    pub options: Options,
    pub controls: Controls,
    pub action: Option<Action>,
    lang: Language,
    page: usize,
    panes: [Browser; 2],
    focus: usize,
    address: Option<location::Address>,
    location_stops: [Vec<(i32, usize)>; 2],
    location_scroll: [i32; 2],
    location_rects: [Rect; 2],
    info_boxes: [text::SelectableText; 2],
    info_focus: Option<usize>,
    context: Option<(ContextTarget, text::ContextMenu)>,
    clipboard: Option<arboard::Clipboard>,
    widgets: Widgets,
    lists: [Rect; 2],
    details: [Rect; 2],
    reverse_consist: bool,
    default_train: bool,
    zoom: f32,
    pan: [f32; 2],
    dragging: bool,
    editor: Editor,
    review: Vec<Vec<String>>,
    review_scroll: usize,
    fields: Vec<Setting>,
    devices: pages::Devices,
    packages: PackageManager,
    folder_edit: Option<(usize, location::Address)>,
    folder_metrics: HashMap<usize, location::LineMetrics>,
    dialog_rx: Option<mpsc::Receiver<DialogResult>>,
    slider: Option<(usize, i32, i32)>,
    number: Option<(usize, String)>,
    options_tab: usize,
    live: bool,
    pub apply: bool,
    inspect: Option<usize>,
    hw: openbve_rhi::HardwareCapabilities,
    cache_usage: Option<(std::time::Instant, u64)>,
    route_env: crate::env_config::RouteEnvironmentStore,
    popup: Option<Hit>,
    status: String,
}

impl Form {
    pub fn new(options: Options, controls: Controls) -> Result<Self> {
        Self::create(options, controls, false)
    }
    fn create(options: Options, controls: Controls, live: bool) -> Result<Self> {
        let fields = pages::fields()?;
        let mut options = options;
        options.canonical_filtering()?;
        for (old, new) in [
            ("dlaa", "dlss4"),
            ("dlaa-rr", "dlss4"),
            ("dlss-rr", "dlss4"),
            ("fsr3-native", "fsr3"),
        ] {
            if options.get("quality", "upscaler") == Some(old) {
                options.set("quality", "upscaler", new)?;
                if old != "dlss-rr" {
                    options.set("quality", "profile", "nativeAA")?;
                }
                if old.ends_with("-rr") {
                    options.set("quality", "rayReconstruction", "true")?;
                }
            }
        }
        let code = options.get("language", "code").unwrap_or("en-US");
        let lang = pages::language(code).or_else(|_| pages::language("en-US"))?;
        let review = fs::read_to_string(settings().join("review.tsv"))
            .unwrap_or_default()
            .lines()
            .map(|s| s.split('\t').map(String::from).collect())
            .collect();
        Ok(Self {
            about: false,
            about_focus: false,
            image_popup: None,
            image_popup_focus: false,
            image_generation: 0,
            updates: Default::default(),
            live,
            apply: false,
            inspect: None,
            hw: crate::hardware::current(),
            cache_usage: None,
            route_env: crate::env_config::RouteEnvironmentStore::load_default(),
            graphics: String::new(),
            panes: [
                Browser::new(&options, 0, !live)?,
                Browser::new(&options, 1, !live)?,
            ],
            focus: 0,
            address: None,
            location_stops: [vec![], vec![]],
            location_scroll: [0; 2],
            location_rects: [[0; 4]; 2],
            info_boxes: Default::default(),
            info_focus: None,
            context: None,
            clipboard: None,
            options,
            controls,
            lang,
            page: 0,
            action: None,
            widgets: Widgets {
                active_page: 0,
                hits: vec![],
                pointer: [-1, -1],
            },
            lists: [[0; 4]; 2],
            details: [[0; 4]; 2],
            reverse_consist: false,
            default_train: true,
            zoom: 1.,
            pan: [0.; 2],
            dragging: false,
            review,
            review_scroll: 0,
            editor: Editor::default(),
            fields,
            devices: pages::Devices::discover(),
            packages: PackageManager::default(),
            folder_edit: None,
            folder_metrics: HashMap::new(),
            dialog_rx: None,
            slider: None,
            number: None,
            options_tab: 0,
            popup: None,
            status: String::new(),
        })
    }
    pub fn customize(&mut self) {
        self.page = 2;
    }
    pub fn needs_poll(&self) -> bool {
        self.dialog_rx.is_some()
            || self.updates.busy()
            || self.page == 2
            || self.panes.iter().any(|p| {
                p.loading || (p.selected.is_some() && p.detail.is_none() && p.error.is_empty())
            })
    }
    fn spawn_dialog<F>(&mut self, work: F)
    where
        F: FnOnce() -> DialogResult + Send + 'static,
    {
        if self.dialog_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.dialog_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }
    pub(super) fn spawn_option_folder_dialog(&mut self, index: usize) {
        let initial = PathBuf::from(self.folder_display_value(index));
        let title = pages::term(&self.lang, "folder").to_owned();
        self.spawn_dialog(move || {
            let res = openbve_rhi::desktop::pick_folder(
                &title,
                initial.is_dir().then_some(initial.as_path()),
            )
            .map_err(anyhow::Error::from);
            DialogResult::OptionFolder(index, res)
        });
    }
    pub(super) fn spawn_package_open_dialog(&mut self) {
        let title = tr(&self.lang, "packages.install_select", "Select Package").to_owned();
        let initial = legacy();
        self.spawn_dialog(move || {
            let res = openbve_rhi::desktop::pick_file(
                &title,
                initial.is_dir().then_some(initial.as_path()),
                &[
                    ("OpenBVE Packages (*.zip;*.l3dpack)", "*.zip;*.l3dpack"),
                    ("All Files (*.*)", "*.*"),
                ],
            )
            .map_err(anyhow::Error::from);
            DialogResult::PackageOpen(res)
        });
    }
    pub(super) fn spawn_create_source_dialog(&mut self) {
        let title = tr(&self.lang, "packages.creation_additems", "Select Folder").to_owned();
        let initial = PathBuf::from(self.packages.create.fields[0].trim());
        let fallback = legacy();
        let start = if initial.is_dir() { initial } else { fallback };
        self.spawn_dialog(move || {
            let res = openbve_rhi::desktop::pick_folder(
                &title,
                start.is_dir().then_some(start.as_path()),
            )
            .map_err(anyhow::Error::from);
            DialogResult::PackageCreateSource(res)
        });
    }
    pub(super) fn spawn_create_save_dialog(&mut self) {
        let title = tr(&self.lang, "packages.creation_save", "Save Package").to_owned();
        let default_name = if self.packages.create.fields[2].trim().is_empty() {
            "package.zip".to_owned()
        } else {
            format!("{}.zip", self.packages.create.fields[2].trim())
        };
        let initial = legacy();
        self.spawn_dialog(move || {
            let res = openbve_rhi::desktop::save_file(
                &title,
                initial.is_dir().then_some(initial.as_path()),
                &default_name,
                &[("ZIP Package (*.zip)", "*.zip")],
            )
            .map_err(anyhow::Error::from);
            DialogResult::PackageCreateSave(res)
        });
    }
    fn poll_dialog(&mut self) {
        let Some(rx) = &self.dialog_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.dialog_rx = None;
                self.apply_dialog_result(result);
            }
            Err(mpsc::TryRecvError::Disconnected) => self.dialog_rx = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
    fn apply_dialog_result(&mut self, result: DialogResult) {
        match result {
            DialogResult::OptionFolder(index, Ok(Some(path))) => {
                if let Some(field) = self.fields.get(index) {
                    let clean = location::display(&path);
                    self.folder_edit = None;
                    if let Err(e) = self.options.set(field.section, field.key, &clean) {
                        self.status = e.to_string();
                    }
                }
            }
            DialogResult::PackageOpen(Ok(Some(path))) => {
                let lang = self.lang.clone();
                if let Err(e) = self.packages.load_archive(&path, &lang) {
                    self.status = e.to_string();
                }
            }
            DialogResult::PackageCreateSource(Ok(Some(path))) => {
                self.packages.commit_create_field();
                self.packages.create.fields[0] = location::display(&path);
            }
            DialogResult::PackageCreateSave(Ok(Some(path))) => {
                self.packages.commit_create_field();
                self.packages.create.fields[1] = location::display(&path);
            }
            DialogResult::OptionFolder(_, Err(e))
            | DialogResult::PackageOpen(Err(e))
            | DialogResult::PackageCreateSource(Err(e))
            | DialogResult::PackageCreateSave(Err(e)) => {
                self.status = format!("{e:#}");
            }
            _ => {}
        }
    }
    pub fn preview_settings(&mut self, kind: &str, route: &Path, train: &Path) -> Result<()> {
        self.panes[0].encoding = 3;
        self.preview(route, train, false)?;
        self.panes[0].detail_tab = 4;
        self.panes[1].detail_tab = 4;
        self.popup = match kind {
            "start-history" => Some(Hit::History(0)),
            "start-signals" => Some(Hit::Signals),
            _ => None,
        };
        Ok(())
    }
    pub fn preview(&mut self, route: &Path, train: &Path, gradient: bool) -> Result<()> {
        self.panes[0].capture(route, false)?;
        self.panes[1].capture(train, true)?;
        self.default_train = self.panes[0]
            .detail
            .as_ref()
            .and_then(|d| d.default_train.as_deref())
            == Some(train);
        self.panes[0].detail_tab = if gradient { 3 } else { 2 };
        Ok(())
    }
    pub fn draw(&mut self, ui: &mut Ui, w: i32, h: i32) -> Result<()> {
        self.poll_dialog();
        if self.live {
            self.live_draw(ui, w, h);
            return Ok(());
        }
        if self.panes[0].poll(&mut self.options, false)? && self.default_train {
            self.suggest();
        }
        self.panes[1].poll(&mut self.options, true)?;
        self.updates.poll(crate::update::enabled(&self.options));
        let (key, fallback, accent, bg) = SECTIONS[self.page];
        self.widgets.hits.clear();
        ui.rect([0, 0, w, h], WHITE);
        ui.rect([0, 0, 158, h], 0xc0c0c0);
        ui.brand(16, 16, 128);
        // formMain.cs:103-121 and UpdatePanelColor convert the designer
        // radio controls to centred buttons on the active title colour.
        ui.rect([0, 160, 158, 176], WHITE);
        ui.rect([0, 162, 158, 172], accent);
        self.widgets.active_page = self.page;
        for (i, (name, english, _, _)) in SECTIONS.iter().enumerate() {
            let r = [8, 176 + i as i32 * 32, 144, 26];
            let title = about::caption(&self.lang, &format!("panel.{name}"), english);
            self.widgets.button(
                ui,
                r,
                Hit::Page(i),
                title,
                i != 1 || !self.review.is_empty(),
            );
        }
        self.widgets.button(
            ui,
            [8, h - 32, 144, 26],
            Hit::Close,
            about::caption(&self.lang, "panel.close", "Close"),
            true,
        );
        self.version_panel(ui, h);
        ui.rect([160, 0, w - 160, 32], accent);
        ui.text(
            168,
            8,
            about::caption(&self.lang, &format!("{key}.title"), fallback),
            14,
            false,
            WHITE,
        );
        ui.rect([160, 34, w - 160, h - 34], bg);
        match self.page {
            0 => self.start(ui, w, h),
            1 => self.review_page(ui, w, h),
            2 => self.controls_page(ui, w, h),
            3 => self.options_page(ui, w, h),
            _ => self.packages_page(ui, w, h),
        }
        if !self.status.is_empty() {
            let height = (h - 500).clamp(0, 186);
            if height > 16 {
                ui.rect([6, 347, 148, height], 0xe8e8e8);
                start::paragraph(ui, [12, 352, 136, height - 12], &self.status, 0);
            }
        }
        if let Some((_, menu)) = &self.context {
            for (r, action) in menu.draw(ui, &self.lang, [w, h], self.widgets.pointer) {
                self.widgets.hit(r, Hit::Context(action));
            }
        }
        if self.updates.dialog {
            self.update_dialog(ui, w, h);
        }
        Ok(())
    }

    pub fn has_text_focus(&self) -> bool {
        self.address.is_some()
            || self.info_focus.is_some()
            || self.folder_edit.is_some()
            || self.packages.create.edit.is_some()
    }

    pub fn move_to(&mut self, x: i32, y: i32) {
        if self.page == 2 && !self.updates.dialog {
            self.editor.drag_to(y, self.controls.bindings.len());
        }
        if self.dragging {
            self.pan[0] += (x - self.widgets.pointer[0]) as f32;
            self.pan[1] += (y - self.widgets.pointer[1]) as f32;
        }
        self.widgets.pointer = [x, y];
        self.drag_address(x);
        if let Some((_, edit)) = &mut self.folder_edit {
            edit.drag_to(x);
        }
        if let Some(edit) = &mut self.packages.create.edit {
            edit.drag_to(x);
        }
        if self.page == 4 {
            if let Some((p, _)) = &self.packages.pending {
                let desc = p.description.clone();
                self.packages.desc_box.mouse_move([x, y], &desc);
            }
            let log = self.packages.result_log.clone();
            self.packages.result_box.mouse_move([x, y], &log);
        }
        for i in 0..2 {
            let source = self.info_text(i).to_owned();
            self.info_boxes[i].mouse_move([x, y], &source);
        }
        if let Some((i, start, w)) = self.slider {
            self.slide(i, start, w);
        }
    }
    pub fn release(&mut self) {
        self.slider = None;
        self.editor.release();
        self.dragging = false;
        self.release_address();
        if let Some((_, edit)) = &mut self.folder_edit {
            edit.stop_drag();
        }
        if let Some(edit) = &mut self.packages.create.edit {
            edit.stop_drag();
        }
        self.packages.desc_box.release();
        self.packages.result_box.release();
        for b in &mut self.info_boxes {
            b.release();
        }
    }
    pub fn press(&mut self) {
        let [x, y] = self.widgets.pointer;
        self.click(x, y, false);
    }
    pub fn click(&mut self, x: i32, y: i32, double: bool) {
        self.click_with_shift(x, y, double, false);
    }
    pub fn click_with_shift(&mut self, x: i32, y: i32, double: bool, shift: bool) {
        self.move_to(x, y);
        self.status.clear();
        if let Err(e) = self.activate(double, shift) {
            self.status = format!("{e:#}");
        }
    }
    pub fn right_click(&mut self, x: i32, y: i32) {
        self.move_to(x, y);
        self.status.clear();
        if self.updates.dialog {
            self.context = None;
            return;
        }
        self.popup = None;
        match self.widgets.hovered() {
            Some(Hit::Location(i)) if self.page == 0 => self.right_click_address(i),
            Some(Hit::Info(i)) if self.page == 0 => {
                self.address = None;
                self.focus = i;
                self.info_focus = Some(i);
                self.info_boxes[1 - i].clear_selection();
                self.info_boxes[i].release();
                let source = self.info_text(i).to_owned();
                let has_sel = self.info_boxes[i].has_selection(&source);
                self.context = Some((
                    ContextTarget::Info(i),
                    text::ContextMenu::read_only(has_sel, !source.is_empty(), [x, y]),
                ));
            }
            Some(Hit::FolderText(i)) if self.page == 3 => self.right_click_folder_text(i),
            Some(Hit::Package(PkgAction::CreateField(i))) if self.page == 4 => {
                let menu = self.packages.right_click_create_field(i, [x, y]);
                self.context = Some((ContextTarget::PackageField(i), menu));
            }
            _ => self.context = None,
        }
    }
    fn apply_context(&mut self, target: ContextTarget, action: text::ContextAction) -> Result<()> {
        match target {
            ContextTarget::Address(i) => {
                if self.focus == i
                    && let Some(edit) = &mut self.address
                {
                    edit.context_action(action, &mut self.clipboard)?;
                }
            }
            ContextTarget::Info(i) => {
                let source = self.info_text(i).to_owned();
                match action {
                    text::ContextAction::SelectAll => self.info_boxes[i].select_all(&source),
                    text::ContextAction::Copy => {
                        let selected = self.info_boxes[i].selected_text(&source).to_owned();
                        text::copy_text(&mut self.clipboard, &selected)?;
                    }
                    text::ContextAction::Cut | text::ContextAction::Paste => {}
                }
            }
            ContextTarget::OptionFolder(i) => {
                if let Some((active, edit)) = &mut self.folder_edit
                    && *active == i
                {
                    edit.context_action(action, &mut self.clipboard)?;
                }
            }
            ContextTarget::PackageField(i) => {
                if self.packages.create.active == Some(i)
                    && let Some(edit) = &mut self.packages.create.edit
                {
                    edit.context_action(action, &mut self.clipboard)?;
                }
            }
        }
        Ok(())
    }
    fn activate(&mut self, double: bool, shift: bool) -> Result<()> {
        let hit = self.widgets.hovered();
        if self.updates.dialog {
            if let Some(Hit::Update(button)) = hit {
                self.update_button(button)?;
            }
            return Ok(());
        }
        if let Some((target, _)) = self.context.take() {
            if let Some(Hit::Context(action)) = hit {
                self.apply_context(target, action)?;
            }
            return Ok(());
        }
        if !matches!(hit, Some(Hit::FolderText(_))) {
            self.commit_folder_edit();
        }
        if !matches!(hit, Some(Hit::Package(PkgAction::CreateField(_)))) {
            self.packages.commit_create_field();
        }
        self.finish_number_only();
        if self.popup.is_some() && !matches!(hit, Some(Hit::Choice(_))) {
            self.popup = None;
            return Ok(());
        }
        if !matches!(hit, Some(Hit::Location(_))) {
            self.address = None;
        }
        if !matches!(hit, Some(Hit::Info(_))) {
            self.info_focus = None;
            for b in &mut self.info_boxes {
                b.clear_selection();
            }
        }
        if let Some(i) = self
            .lists
            .iter()
            .zip(self.details.iter())
            .position(|(list, detail)| {
                contains(*list, self.widgets.pointer) || contains(*detail, self.widgets.pointer)
            })
        {
            self.focus = i;
        }
        let Some(hit) = hit else {
            if self.page == 4 {
                if self.packages.view == PkgView::Install
                    && let Some((p, _)) = &self.packages.pending
                {
                    let desc = p.description.clone();
                    self.packages
                        .desc_box
                        .mouse_down(self.widgets.pointer, double, shift, &desc);
                } else if self.packages.view == PkgView::Result {
                    let log = self.packages.result_log.clone();
                    self.packages
                        .result_box
                        .mouse_down(self.widgets.pointer, double, shift, &log);
                }
            }
            return Ok(());
        };
        match hit {
            Hit::Link(about::Link::About) => {
                self.release();
                self.editor.cancel();
                self.about = true;
                self.about_focus = true;
            }
            Hit::Link(about::Link::Updates) => self.open_updates(),
            Hit::Update(_) | Hit::Context(_) => {}
            Hit::Link(link) => link.open()?,
            Hit::OptionsTab(index) => {
                self.options_tab = index;
                self.inspect = None;
            }
            Hit::Preset(i) => self.preset(i)?,
            Hit::AutoDetect => self.preset(crate::hardware::auto(self.capabilities()))?,
            Hit::Apply => self.apply = true,
            Hit::Close => self.action = Some(Action::Close),
            Hit::Page(i) => {
                self.page = i;
                self.editor.cancel();
                self.popup = None;
                self.context = None;
            }
            Hit::Start => self.launch()?,
            Hit::Reverse => self.reverse_consist = !self.reverse_consist,
            Hit::History(i) => {
                self.focus = i;
                self.popup = Some(hit);
            }
            Hit::Signals
            | Hit::RouteHeading
            | Hit::RouteRegion
            | Hit::Mode
            | Hit::Browser(_, 2) => self.popup = Some(hit),
            Hit::Setting(i) => self.option_hit(i)?,
            Hit::FolderText(i) => self.click_folder_text(i, double, shift),
            Hit::Package(action) => self.package_action(action, double, shift)?,
            Hit::Adjust(i, d) => self.setting_input(i, d)?,
            Hit::Slide(i, start, w) => {
                self.slider = Some((i, start, w));
                self.slide(i, start, w);
            }
            Hit::Plugin(i) => self.devices.selected = Some(i),
            Hit::EnablePlugin => self.devices.toggle(&mut self.options)?,
            Hit::ConfigPlugin => self.devices.config()?,
            Hit::Encoding(i, n) => {
                self.popup = Some(Hit::Browser(i, 2));
                self.choose(n)?;
            }
            Hit::Browser(i, n) => {
                self.focus = i;
                self.panes[i].highlighted = None;
                self.panes[i].tab = n;
                self.panes[i].offset = 0;
            }
            Hit::Item(i, index) => {
                self.focus = i;
                if let Some(item) = self.panes[i].items().get(index).cloned() {
                    if item.folder {
                        if double {
                            self.navigate(i, item.path, false);
                        } else {
                            self.panes[i].highlighted = Some(index);
                        }
                    } else {
                        if i == 1 {
                            self.default_train = false;
                        } else {
                            self.reset_map();
                        }
                        self.panes[i].select_saved(item.path, &self.options, i == 1);
                    }
                }
            }
            Hit::Location(i) => self.click_address(i, double, shift),
            Hit::Root(i) => self.navigate(i, self.panes[i].root.clone(), false),
            Hit::Info(i) => {
                self.focus = i;
                self.info_focus = Some(i);
                self.info_boxes[1 - i].clear_selection();
                let source = self.info_text(i).to_owned();
                self.info_boxes[i].mouse_down(self.widgets.pointer, double, shift, &source);
            }
            Hit::Detail(i, n) => {
                self.focus = i;
                self.panes[i].detail_tab = n;
                self.info_boxes[i].reset();
                self.reset_map();
            }
            Hit::ImagePreview(i) => {
                self.focus = i;
                if let Some(data) = &self.panes[i].detail {
                    let full = data
                        .image_path
                        .as_deref()
                        .and_then(browser::load_full_image)
                        .or_else(|| data.image.clone());
                    if let Some(image) = full {
                        self.image_generation = self.image_generation.wrapping_add(1);
                        self.image_popup = Some(ImagePopup {
                            image,
                            title: "ModernBVE".to_owned(),
                            generation: self.image_generation,
                        });
                        self.image_popup_focus = true;
                    }
                }
            }
            Hit::PackageImage => {
                if let Some((_, Some(image))) = &self.packages.pending {
                    self.image_generation = self.image_generation.wrapping_add(1);
                    self.image_popup = Some(ImagePopup {
                        image: image.clone(),
                        title: "ModernBVE".to_owned(),
                        generation: self.image_generation,
                    });
                    self.image_popup_focus = true;
                }
            }
            Hit::Scroll(i, n) => self.scroll_list(i, n),
            Hit::UseDefault => {
                self.default_train = !self.default_train;
                if self.default_train {
                    self.suggest();
                }
            }
            Hit::Map => {
                if double {
                    self.reset_map();
                } else {
                    self.dragging = true;
                }
            }
            Hit::Zoom(n) => {
                if n == 0 {
                    self.reset_map();
                } else {
                    self.zoom_by(n, false);
                }
            }
            Hit::Edit(action) => self.edit(action, double)?,
            Hit::Choice(n) => self.choose(n)?,
        }
        Ok(())
    }

    pub fn wheel(&mut self, lines: i32) {
        if self.updates.dialog {
            return;
        }
        self.context = None;
        let delta = lines.clamp(-10, 10);
        match self.page {
            0 => {
                for i in 0..2 {
                    if contains(self.lists[i], self.widgets.pointer) {
                        self.scroll_list(i, -delta * 3);
                    }
                    if contains(self.details[i], self.widgets.pointer) {
                        if i == 0 && matches!(self.panes[i].detail_tab, 2 | 3) {
                            self.zoom_by(delta, true);
                        } else {
                            self.info_boxes[i].wheel(delta);
                        }
                    }
                }
            }
            1 => {
                self.review_scroll = self
                    .review_scroll
                    .saturating_add_signed((-3 * delta) as isize)
                    .min(self.review.len().saturating_sub(2))
            }
            2 => self.editor.scroll(-3 * delta, self.controls.bindings.len()),
            3 if self.options_tab == 2 => {
                self.devices.scroll = self
                    .devices
                    .scroll
                    .saturating_add_signed(-delta as isize)
                    .min(self.devices.count())
            }
            3 => {
                if let Err(e) = self.option_wheel(delta) {
                    self.status = e.to_string();
                }
            }
            4 => match self.packages.view {
                PkgView::List => {
                    let max = self.packages.current_list().len().saturating_sub(1);
                    self.packages.scroll = self
                        .packages
                        .scroll
                        .saturating_add_signed((-3 * delta) as isize)
                        .min(max);
                }
                PkgView::Install => self.packages.desc_box.wheel(delta),
                PkgView::Result => self.packages.result_box.wheel(delta),
                PkgView::Create => {}
            },
            _ => {}
        }
    }
    pub fn key(&mut self, code: KeyCode, text: &str, modifiers: i32) {
        if self.updates.dialog {
            if code == KeyCode::Escape {
                self.updates.dialog = false;
            }
            return;
        }
        if code == KeyCode::Escape && self.context.take().is_some() {
            return;
        }
        self.context = None;
        if self.live && code == KeyCode::Enter && modifiers == 2 {
            self.finish_number();
            self.apply = true;
            return;
        }
        if self.page == 3
            && (self.edit_folder_key(code, text, modifiers) || self.edit_number(code, text))
        {
            return;
        }
        if self.page == 4
            && self.packages.view == PkgView::Create
            && let Some(edit) = &mut self.packages.create.edit
        {
            match code {
                KeyCode::Escape => {
                    self.packages.create.edit = None;
                    self.packages.create.active = None;
                }
                KeyCode::Enter | KeyCode::NumpadEnter => self.packages.commit_create_field(),
                KeyCode::Tab => {
                    let next = self.packages.create.active.map_or(0, |i| (i + 1) % 7);
                    self.packages.commit_create_field();
                    let (rect, stops, scroll) = self.packages.create.metrics[next].clone();
                    self.packages.create.active = Some(next);
                    self.packages.create.edit = Some(location::Address::new(
                        self.packages.create.fields[next].clone(),
                        stops,
                        scroll,
                        rect,
                    ));
                }
                _ => {
                    if let Err(e) = edit.edit(code, text, modifiers, &mut self.clipboard) {
                        self.status = e.to_string();
                    }
                }
            }
            return;
        }
        if self.page == 0 && self.popup.is_none() && self.browser_key(code, text, modifiers) {
            return;
        }
        if self.page == 2 && self.editor_key(code, text, modifiers) {
            return;
        }
        if code == KeyCode::Escape {
            if self.popup.take().is_none() {
                self.action = Some(Action::Close);
            }
        } else if self.page == 0
            && code == KeyCode::Enter
            && let Err(e) = self.launch()
        {
            self.status = e.to_string();
        }
    }
    fn launch(&mut self) -> Result<()> {
        let mut next = self.options.clone();
        let mut selection = |i: usize| -> Result<PathBuf> {
            let pane = &self.panes[i];
            anyhow::ensure!(pane.detail.is_some(), "Select a valid route and train.");
            let path = pane.selected.as_ref().context("Missing selection")?;
            next.remember(RECENT[i], path)?;
            next.set_encoding(i == 1, path, ENCODINGS[pane.encoding].1)?;
            next.set("encoding", if i == 0 { "route" } else { "train" }, "Auto")?;
            next.set(
                "folders",
                if i == 0 { "route" } else { "train" },
                &pane.dir.to_string_lossy(),
            )?;
            Ok(path.clone())
        };
        self.action = Some(Action::Start(
            selection(0)?,
            selection(1)?,
            self.reverse_consist,
        ));
        self.options = next;
        Ok(())
    }
}

impl Form {
    #[cfg(all(windows, test))]
    pub fn change_setting(&mut self, key: &str, val: &str) -> Result<()> {
        let index = self
            .fields
            .iter()
            .position(|f| f.key == key)
            .context("missing setting")?;
        anyhow::ensure!(
            crate::hardware::visible(crate::hardware::current(), key, val),
            "hidden option {key}={val}"
        );
        self.select_setting(index, val)
    }
    pub fn in_game(c: Options, controls: Controls) -> Result<Self> {
        let mut form = Self::create(c, controls, true)?;
        form.options_preview(3);
        Ok(form)
    }
    pub fn failure(&mut self, msg: String) {
        self.apply = false;
        self.status = msg;
    }
    fn live_draw(&mut self, ui: &mut Ui, w: i32, h: i32) {
        self.widgets.hits.clear();
        self.widgets.active_page = self.page;
        ui.fill([0, 0, w, h], 0x101d28, 185);
        ui.rect([160, 0, w - 160, h], SECTIONS[3].3);
        ui.rect([160, 0, w - 160, 32], 0x597737);
        let title = pages::term(
            &self.lang,
            if self.page == 2 {
                "panel.controls"
            } else {
                "panel.options"
            },
        );
        ui.text(172, 7, title, 16, true, WHITE);
        ui.brand(29, 22, 100);
        for (n, id, key) in [
            (0, Hit::Page(3), "panel.options"),
            (1, Hit::Page(2), "panel.controls"),
            (2, Hit::Apply, "apply"),
            (3, Hit::Close, "cancel"),
        ] {
            self.widgets.button(
                ui,
                [9, 148 + n * 37, 142, 29],
                id,
                pages::term(&self.lang, key),
                true,
            );
        }
        label(
            ui,
            [18, 306, 138, 25],
            "Ctrl + Enter   /   Esc",
            false,
            WHITE,
        );
        let mut y = 343;
        for s in [
            self.hw.architecture,
            &format!("{} MiB", self.hw.dedicated >> 20),
            &format!("{} CPU", self.hw.logical),
        ] {
            label(ui, [18, y, 136, 20], s, false, WHITE);
            y += 22;
        }
        if !self.status.is_empty() {
            ui.rect([7, 425, 146, 180], 0xffefde);
            start::paragraph(ui, [10, 430, 140, 166], &self.status, 0);
        }
        if self.page == 2 {
            self.controls_page(ui, w, h);
        } else {
            self.options_page(ui, w, h);
        }
    }
}
