//! The same HUD list is submitted to the swapchain and golden image path.
//! See Overlays.HUD.cs, Timetable.cs, Menu.SingleMenu.cs.
mod messages;
mod options;
mod readout;
mod route_info;
pub(crate) mod switches;
use crate::{
    desktop::View,
    scene::{Sources, Viewpoint},
    ui::{self, Ui},
};
use anyhow::{Context, Result};
use openbve_formats::{
    interface::{HudElement, Language, read_hud},
    route::{Event, Route, Side, Station, Stop, StopMode},
    train::HandleType,
};
use openbve_math::TrackDirection;
use openbve_sim::{Direction, Train};
pub use options::Interface;
use options::Notice;
use std::path::{Path, PathBuf};

#[derive(Default, Copy, Clone, PartialEq)]
pub enum Menu {
    #[default]
    Hidden,
    Main,
    Jump,
    Controls,
    Assign,
    Reset,
    Quit,
    Errors,
}
#[derive(Clone, Copy)]
struct MenuRows {
    menu: Menu,
    scale: crate::ui::Scale,
    rect: [i32; 4],
    start: usize,
    step: i32,
}
impl MenuRows {
    fn hit(self, position: [f64; 2]) -> Option<usize> {
        let [x, y] = self.scale.pointer(position);
        let [left, top, width, height] = self.rect;
        ((left..left + width).contains(&x) && (top..top + height).contains(&y))
            .then(|| self.start + ((y - top) / self.step) as usize)
    }
}
impl State {
    pub fn point_menu(&mut self, position: [f64; 2]) -> bool {
        let Some(rows) = self
            .menu_rows
            .get()
            .filter(|r| r.menu == self.menu && self.menu != Menu::Assign)
        else {
            return false;
        };
        if let Some(row) = rows.hit(position) {
            self.selected = row;
            return true;
        }
        false
    }
}

#[derive(Default)]
pub struct State {
    menu_rows: std::cell::Cell<Option<MenuRows>>,
    pub options: Option<std::cell::RefCell<crate::launcher::Form>>,
    pub console: crate::debug::Console,
    pub audio_error: Option<String>,
    pub temporal_error: Option<String>,
    pub load_log: std::sync::OnceLock<Vec<String>>,
    pub notice: Option<(f64, String)>,
    pub boarding_complete: Option<(usize, f64)>,
    pub hide_cab: bool,
    strict_panel: bool,
    pub show_events: bool,
    pub clock: bool,
    pub show_fps: bool,
    pub interface: Interface,
    pub ats_debug: bool,
    pub expert: bool,
    pub no_culling: bool,
    pub route_info: route_info::Mode,
    pub switch_map: Option<switches::Dialog>,
    notifications: Vec<Notice>,
    pub readout: readout::Readout,
    pub speed: u8,
    pub gradient: u8,
    pub distance: u8,
    pub menu: Menu,
    pub selected: usize,
    pub pause: bool,
    pub fast: bool,
    pub waiting_for_scenery: bool,
    pub scroll: i32,
    pub elapsed: f64,
    pub paper: bool,
    pub legacy_rain: Option<i32>,
    pub monitor: bool,
    pub commands: Vec<String>,
}
impl State {
    pub fn record_load(
        &self,
        sources: &crate::scene::Sources,
        report: &crate::assets::LoadReport,
        route: &crate::Route,
    ) {
        // The initial load snapshot stays available to F9 after the first page retires.
        self.load_log.get_or_init(|| {
            let mut lines = Vec::new();
            for log in [sources.sounds.as_ref(), report] {
                lines.extend(
                    log.missing
                        .iter()
                        .map(|name| format!("File not found: {name}")),
                );
                lines.extend(log.errors.iter().map(|msg| format!("Error: {msg}")));
                lines.extend(log.warnings.iter().map(|msg| format!("Warning: {msg}")));
            }
            lines.extend(route.warnings.iter().map(|e| {
                format!(
                    "{}:{}  {}",
                    e.path.file_name().unwrap_or_default().to_string_lossy(),
                    e.line,
                    e.message
                )
            }));
            if std::env::var("OPENBVE_LOAD_LOG").as_deref() == Ok("1") {
                for line in &lines {
                    eprintln!("Load: {line}");
                }
            }
            for line in &lines {
                crate::debug::log(crate::debug::Level::Warn, "sim", format!("F9 {line}"));
            }
            lines
        });
    }
    // ProcessControls.Digital.cs keeps the interior viewpoint and hides
    // all player car sections. Other trains and plugin values stay live.
    pub fn resolve_panel(&mut self, action: crate::Action) -> crate::Action {
        use crate::Action;
        match action {
            Action::CabNoPanel => {
                self.hide_cab = true;
                return Action::Camera(crate::Camera::Cab);
            }
            Action::Camera(_) | Action::HeadOut(_) => self.hide_cab = false,
            _ => {}
        }
        action
    }
    pub fn from_settings(settings: &crate::Config) -> Self {
        Self {
            readout: readout::Readout::new(settings),
            strict_panel: settings.get("simulation", "enablebvetshacks") == Some("false"),
            expert: settings
                .get("simulation", "mode")
                .is_some_and(|v| v.eq_ignore_ascii_case("expert")),
            ..Self::default()
        }
    }
    pub fn paused(&self) -> bool {
        self.pause || self.menu != Menu::Hidden || self.switch_map.is_some()
    }
}
/// RouteManager2/Events/Station.cs + Overlays.HUD.cs:184-267.
/// OpenBVE enters a station when the train front crosses `StationStartEvent`
/// (the `.Sta`/`.Station` block at the entry end of the platform) and leaves
/// when the rear axle clears `StationEndEvent` (`last_stop + forward + block`),
/// hiding the stop indicator once boarding begins, after completion, or in Expert mode.
fn active_station<'a>(
    route: &'a Route,
    t: &Train,
    expert: bool,
) -> Option<(&'a Station, &'a Stop, f64)> {
    if expert {
        return None;
    }
    let reverse = route.settings.config.direction == TrackDirection::Reverse;
    let interval = route.settings.config.interval.0.max(0.);
    let front = t.position();
    let rear = front - t.length();
    stops(route, t).into_iter().rev().find_map(|i| {
        if matches!(
            t.station(),
            openbve_sim::StationState::Boarding { station, .. }
                | openbve_sim::StationState::Completed(station)
                if station == i
        ) {
            return None;
        }
        let s = &route.stations[i];
        if s.dummy {
            return None;
        }
        let stop = t.station_stop(s)?;
        let start = route
            .events
            .iter()
            .find_map(|e| {
                matches!(e.kind, Event::StationStart(idx) if idx == i).then_some(e.position.0)
            })
            .unwrap_or(s.position.0);
        let fallback_end = s
            .stops
            .last()
            .map_or(stop.position.0 + stop.forward, |last| {
                last.position.0 + last.forward
            })
            + interval;
        let end = route
            .events
            .iter()
            .find_map(|e| {
                matches!(e.kind, Event::StationEnd(idx) if idx == i).then_some(e.position.0)
            })
            .unwrap_or(fallback_end);
        let (lo, hi) = if reverse {
            (
                end.min(stop.position.0 - stop.backward),
                start.max(stop.position.0 + stop.forward),
            )
        } else {
            (
                start.min(stop.position.0 - stop.backward),
                end.max(stop.position.0 + stop.forward),
            )
        };
        let inside = if reverse {
            front <= hi && rear > lo
        } else {
            front >= lo && rear < hi
        };
        inside.then_some((s, stop, stop.position.0 - front))
    })
}

pub fn stops(route: &Route, t: &Train) -> Vec<usize> {
    route
        .stations
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            (!matches!(s.stop_mode, StopMode::AllPass | StopMode::PlayerPass)
                && t.station_stop(s).is_some())
            .then_some(i)
        })
        .collect()
}
struct Skin {
    show_warnings: bool,
    show_errors: bool,
    expert: bool,
    dir: PathBuf,
    elements: Vec<HudElement>,
    lang: Language,
    arcade: bool,
}
impl Skin {
    fn read(monitor: bool) -> Result<Self> {
        let cfg = ui::options()?;
        let root = ui::asset().join("In-game");
        let dir = root.join(cfg.get("interface", "folder").unwrap_or("Default"));
        let dir = if dir.join("interface.cfg").is_file() {
            dir
        } else {
            root.join("Default")
        };
        let languages = ui::asset().join("Languages");
        let lang = Language::read(&languages.join(format!(
            "{}.xlf",
            cfg.get("language", "code").unwrap_or("en-US")
        )))
        .or_else(|_| Language::read(&languages.join("en-US.xlf")))?;
        let mut elements = read_hud(&dir.join("interface.cfg"))?;
        // A real per-index skin element exercises the TGMT selector without
        // changing the original Default skin or adding diagnostic lamps in game.
        if monitor {
            elements.extend(openbve_formats::interface::parse_hud(
                "[element]\nsubject=ats70\nposition=-4,-28\nalignment=1,1\ncentermiddle=handle_back.png,handle_overlay.png\ntext=70\ntextalignment=0,0\nbackcolor=0,0,0,180\noverlaycolor=255,255,255,64"
            )?);
        }
        Ok(Self {
            expert: cfg
                .get("simulation", "mode")
                .is_some_and(|m| m.eq_ignore_ascii_case("expert")),
            show_errors: !cfg
                .get("verbosity", "showErrorMessages")
                .is_some_and(|v| v.eq_ignore_ascii_case("false")),
            show_warnings: !cfg
                .get("verbosity", "showWarningMessages")
                .is_some_and(|v| v.eq_ignore_ascii_case("false")),
            dir,
            elements,
            lang,
            arcade: cfg.get("simulation", "mode") == Some("Arcade"),
        })
    }
}
fn align(a: i8, room: i32) -> i32 {
    match a {
        -1 => 0,
        1 => room,
        _ => room / 2,
    }
}
fn clock(seconds: f64) -> String {
    let t = seconds.rem_euclid(86400.) as i32;
    format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
}
fn shadow(ui: &mut Ui, x: i32, y: i32, text: &str, size: i32, c: u32) {
    ui.text(x + 1, y + 1, text, size, false, 0);
    ui.text(x, y, text, size, false, c);
}
fn indicator(
    ui: &mut Ui,
    e: &HudElement,
    dir: &Path,
    [w, h]: [i32; 2],
    text: &str,
    dy: i32,
    lit: bool,
) {
    let names = e.images.get("centermiddle");
    let mut sprite = |i: usize| {
        names
            .and_then(|v| v.get(i))
            .and_then(|s| ui.bitmap(&dir.join(s)))
    };
    let back = sprite(0);
    let front = sprite(1);
    let size = match e.text_size {
        0 => 12,
        1 => 14,
        2 => 16,
        _ => 20,
    };
    let width = ui.width(text, size, false);
    let (sw, sh) = back.map_or((width, size + 4), |s| (s.width as i32, s.height as i32));
    let x = align(e.alignment[0], w - sw) + e.position[0] as i32;
    let y = align(e.alignment[1], h - sh) + e.position[1] as i32 + dy;
    if let Some(s) = back {
        ui.sprite(
            [x, y, sw, sh],
            s,
            if lit {
                0xff27c0ff
            } else {
                u32::from_le_bytes(e.back_color)
            },
        )
    }
    let left = x + align(e.text_alignment[0], sw - width) + e.text_position[0] as i32;
    let top = y + align(e.text_alignment[1], sh - size) + e.text_position[1] as i32;
    if e.text_shadow {
        ui.text(left + 1, top + 1, text, size, false, 0);
    }
    let [r, g, b, _] = e.text_color;
    ui.text(
        left,
        top,
        text,
        size,
        false,
        if lit {
            0x201800
        } else if text == "HLD" {
            0x48ec74
        } else {
            u32::from_be_bytes([0, r, g, b])
        },
    );
    if let Some(s) = front {
        ui.sprite([x, y, sw, sh], s, u32::from_le_bytes(e.overlay_color))
    }
}
#[derive(Default)]
pub struct Overlay {
    messages: messages::Messages,
    route_info: route_info::Chart,
    ui: Option<Ui>,
    skin: Option<Skin>,
    pub(crate) instruments: crate::assets::Instruments,
}
pub struct FrameUi<'a> {
    pub animated_cab: bool,
    pub report: &'a crate::assets::LoadReport,
    pub capture: bool,
    pub dpi: f64,
    pub extent: [u32; 2],
    pub view: &'a Viewpoint<'a>,
    pub hud: &'a View,
    pub fps: Option<f64>,
    pub route: &'a Route,
    pub sources: &'a Sources,
    pub inputs: &'a crate::assets::Inputs<'a>,
}
impl Overlay {
    pub fn reposition(&mut self) {
        self.instruments.reset_clock();
        self.messages.reset_station();
    }
    pub fn draw(&mut self, frame: FrameUi<'_>) -> Result<&Ui> {
        if self.ui.is_none() {
            self.ui = Some(Ui::new()?);
            self.skin = Some(Skin::read(frame.view.ui.monitor)?);
        }
        let skin = self.skin.as_ref().context("missing HUD")?;
        let ui = self.ui.as_mut().context("missing UI")?;
        let FrameUi {
            animated_cab,
            report,
            capture,
            dpi,
            extent,
            view,
            hud,
            fps,
            route,
            sources,
            inputs,
        } = frame;
        let t = view.world.train(view.id).context("player train")?;
        let state = view.ui;
        ui.begin(extent);
        if let Some(options) = &state.options {
            ui.scale = sources.ui_scale.resolve(dpi).fit(extent, [859, 661]);
            let [w, h] = ui.scale.extent(extent);
            options.borrow_mut().draw(ui, w, h)?;
            return Ok(ui);
        }
        if let Some(map) = &state.switch_map {
            ui.scale = sources.ui_scale.resolve(dpi).fit(extent, [400, 225]);
            map.draw(ui, &skin.lang, view.world, ui.scale.extent(extent));
            state.console.draw(ui, ui.scale.extent(extent));
            return Ok(ui);
        }
        let mut embedded = false;
        if view.mode == crate::Camera::Cab
            && !state.hide_cab
            && t.has_driver_cab()
            && !animated_cab
            && let Some(folder) = &sources.train
        {
            embedded = self.instruments.draw(
                ui,
                folder,
                inputs,
                extent,
                view.panel_transform,
                state.strict_panel,
            )? || inputs.embedded_table;
        } else {
            self.instruments.advance_weather(*inputs);
        }
        // The panel is calibrated to the physical viewport. Only the HUD uses logical units.
        ui.scale = sources.ui_scale.resolve(dpi).fit(extent, [400, 225]);
        let size = ui.scale.extent(extent);
        let w = size[0];
        let normal = !state.ats_debug && state.interface == Interface::Normal;
        let diagnostics_height = 22 + 18 * hud.diagnostics.len() as i32;
        let c = view.controls;
        let brake = if c.emergency {
            "EB".to_string()
        } else if c.hold {
            "HLD".into()
        } else if c.brake > 0 {
            format!("B{}", c.brake)
        } else {
            "N".into()
        };
        let power = if c.power == 0 {
            "N".into()
        } else {
            format!("P{}", c.power)
        };
        let single = t.specification().handles.kind == HandleType::Single;
        let station = active_station(route, t, skin.expert || state.expert);
        for e in skin.elements.iter().filter(|_| normal) {
            let mut dy = 0;
            let mut lit = false;
            let text = match e.subject.as_str() {
                "ai" if view.automatic => "A.I.".into(),
                "clock" if state.clock => clock(view.world.time()),
                "fps" if state.show_fps => format!("{:.0} fps", fps.unwrap_or_default()),
                "speed" => match state.speed {
                    1 => format!("{:.2} km/h", t.speed().abs() * 3.6),
                    2 => format!("{:.2} mph", t.speed().abs() * 3.6 / 1.609344),
                    _ => continue,
                },
                "gradient" if state.gradient != 0 => {
                    let grade = route
                        .track
                        .follow(openbve_math::TrackDistance(t.position()), false)?
                        .pitch_per_mille;
                    let arrow = if grade < 0. { "↘" } else { "↗" };
                    match state.gradient {
                        _ if grade.abs() < 0.001 => "Level".into(),
                        1 => format!("{:.2}% {arrow}", grade.abs() / 10.),
                        2 => format!("1 in {:.0} {arrow}", 1000. / grade.abs()),
                        _ => format!("{:.2}‰ {arrow}", grade.abs()),
                    }
                }
                "distnextstation" | "distnextstation2" if state.distance != 0 => {
                    let Some((name, distance)) = stops(route, t).into_iter().find_map(|i| {
                        let s = &route.stations[i];
                        let distance = t.station_stop(s)?.position.0 - t.position();
                        (distance >= 0.).then_some((&s.name, distance))
                    }) else {
                        continue;
                    };
                    if e.subject.ends_with('2') {
                        name.clone()
                    } else if state.distance == 1 {
                        format!("{:.2} km", distance / 1000.)
                    } else {
                        format!("{:.2} mi", distance / 1609.344)
                    }
                }
                "reverser" => match c.direction {
                    Direction::Forward => "F",
                    Direction::Neutral => "N",
                    Direction::Reverse => "B",
                }
                .into(),
                "locobrake" if t.loco_brake_limit() > 0 => {
                    if c.emergency {
                        "EB".to_owned()
                    } else if t.loco_brake() == 0 {
                        "N".to_owned()
                    } else {
                        format!("B{}", t.loco_brake())
                    }
                }
                "brake" if !single => brake.clone(),
                "power" if !single => power.clone(),
                "single" if single => {
                    if c.brake > 0 || c.emergency || c.hold {
                        brake.clone()
                    } else {
                        power.clone()
                    }
                }
                "doorsleft" if t.doors.fraction()[0] > 0. => "L".into(),
                "doorsright" if t.doors.fraction()[1] > 0. => "R".into(),
                "score" if skin.arcade => view
                    .world
                    .score(view.id)
                    .map(|s| format!("{} / {}", s.current, s.maximum))
                    .unwrap_or_default(),
                "messages" => {
                    let sound = &sources.sounds;
                    let mut counts = [
                        sound.missing.len() + report.missing.len(),
                        sound.errors.len() + report.errors.len(),
                        sound.warnings.len() + report.warnings.len() + route.warnings.len(),
                    ];
                    if !skin.show_errors {
                        counts[0] = 0;
                        counts[1] = 0;
                    }
                    if !skin.show_warnings {
                        counts[2] = 0;
                    }
                    let msgs = &mut self.messages;
                    if capture {
                        *msgs = Default::default();
                    }
                    msgs.tick(state.elapsed, counts, e);
                    if !skin.expert
                        && let openbve_sim::StationState::Boarding { station, .. }
                        | openbve_sim::StationState::Completed(station) = t.station()
                        && let Some(s) = route.stations.get(station)
                    {
                        if capture
                            && let Some((i, when)) = state.boarding_complete
                            && i == station
                            && view.world.time() - when < 5.
                            && s.kind == openbve_formats::route::StationType::Normal
                        {
                            msgs.departure(&skin.lang, false, 5. - (view.world.time() - when));
                        }
                        msgs.station(
                            &skin.lang,
                            t.station(),
                            &s.name,
                            s.kind,
                            view.world
                                .score(view.id)
                                .and_then(|score| score.stops.last())
                                .copied(),
                            view.world.time(),
                        );
                    }
                    state.readout.update(msgs, &skin.lang, state.elapsed);
                    for notice in &state.notifications {
                        if notice.expires > state.elapsed {
                            msgs.put(
                                notice.kind,
                                notice.text(&skin.lang),
                                notice.expires - state.elapsed,
                            );
                        }
                    }
                    if let Some((expires, text)) = &state.notice
                        && *expires > state.elapsed
                    {
                        msgs.put(
                            messages::Kind::Notice,
                            text.clone(),
                            *expires - state.elapsed,
                        );
                    }
                    if let Some(msg) = hud.diagnostics.iter().find(|s| s.starts_with("ATS FAILED"))
                    {
                        msgs.put(messages::Kind::Plugin, msg.clone(), 1.);
                    }
                    let top = 0;
                    let bottom = msgs.draw(ui, e, size, capture, top);
                    if let Some((s, stop, d)) = station {
                        let x = e.position[0] as i32;
                        let y = bottom.max(top + e.position[1] as i32) - 18;
                        let ok = d <= stop.backward && d >= -stop.forward;
                        let col = if ok {
                            0x66ff80
                        } else if d < 0. {
                            0xff6040
                        } else {
                            0xffdb58
                        };
                        shadow(ui, x, y + 22, &format!("{}   {d:+.2} m", s.name), 16, col);
                        ui.fill([x, y + 46, 164, 6], 0, 180);
                        ui.rect([x + 72, y + 46, 20, 6], 0x238433);
                        let scale = if d >= 0. { stop.backward } else { stop.forward }.max(0.01);
                        ui.rect(
                            [
                                x + 81 - (d / scale * 10.).clamp(-80., 80.) as i32,
                                y + 44,
                                3,
                                10,
                            ],
                            col,
                        );
                    }
                    continue;
                }
                v if v.starts_with("stop") => {
                    let Some((s, stop, d)) = station else {
                        continue;
                    };
                    let side = match s.doors {
                        Side::Left => "stopleft",
                        Side::Right => "stopright",
                        Side::Both if v.starts_with("stopleft") => "stopleft",
                        Side::Both => "stopright",
                        _ => "stopnone",
                    };
                    if !v.starts_with(side) {
                        continue;
                    }
                    if v.ends_with("tick") {
                        let scale = if d >= 0. { stop.backward } else { stop.forward }.max(0.01);
                        dy = ((d / scale).clamp(-1., 1.) * f64::from(e.value[0])) as i32;
                    }
                    String::new()
                }
                "ats" if e.ats.is_none() => {
                    // Overlays.Lamp.cs 114-195, Overlays.ATS.cs 60-160.
                    // The automatic group belongs to OpenBveAts. External
                    // plugins use explicitly configured ats0..ats255 entries.
                    if let Some(p) = view.panel.filter(|p| p.len() >= 272)
                        && sources
                            .train
                            .as_ref()
                            .is_some_and(|folder| folder.join("OpenBveAts.dll").is_file())
                    {
                        let d = &t.specification().devices;
                        let mut labels = Vec::new();
                        if d.ats_sn || d.ats_p {
                            labels.extend([(256, "ATS"), (258, "ATS RUN")]);
                        }
                        if d.ats_p {
                            labels.extend([
                                (259, "P POWER"),
                                (260, "PATTERN"),
                                (261, "OVERRIDE"),
                                (262, "P BRAKE"),
                                (263, "ATS-P"),
                                (264, "FAILURE"),
                            ]);
                        }
                        if d.atc {
                            labels.extend([
                                (265, "ATC"),
                                (266, "POWER"),
                                (267, "ATC USE"),
                                (268, "ATC EB"),
                            ]);
                        }
                        if d.eb {
                            labels.push((270, "EB"));
                        }
                        if d.constant_speed {
                            labels.push((269, "CONST"));
                        }
                        for (i, (idx, label)) in labels.into_iter().rev().enumerate() {
                            indicator(
                                ui,
                                e,
                                &skin.dir,
                                size,
                                label,
                                -(i as i32) * e.value[1] as i32,
                                p[idx] != 0,
                            );
                        }
                    }
                    continue;
                }
                _ if e.ats.is_some() => {
                    let index = e.ats.unwrap_or_default();
                    lit = view
                        .panel
                        .and_then(|p| p.get(usize::from(index)))
                        .is_some_and(|v| *v != 0);
                    if e.text.is_empty() {
                        format!("{index}")
                    } else {
                        e.text.clone()
                    }
                }
                _ => continue,
            };
            indicator(ui, e, &skin.dir, size, &text, dy, lit);
        }
        self.route_info
            .draw(ui, state.route_info, route, t.position(), size);
        if state.show_events && normal {
            let next = route
                .events
                .partition_point(|e| e.position.0 < t.position());
            for (row, event) in route.events[next..].iter().take(6).enumerate() {
                let kind = match event.kind {
                    openbve_formats::route::Event::Transponder { kind, data, .. } => {
                        format!("Beacon {kind} ({data})")
                    }
                    ref other => format!("{other:?}")
                        .split([' ', '('])
                        .next()
                        .unwrap_or_default()
                        .to_owned(),
                };
                shadow(
                    ui,
                    10,
                    80 + row as i32 * 18,
                    &format!("{:.1} m  {kind}", event.position.0 - t.position()),
                    14,
                    0xffe680,
                );
            }
        }
        if state.ats_debug {
            ui.fill([0, 0, w, size[1]], 0x585858, 160);
            ui.fill([4, 4, 166, 18], 0x599fe6, 204);
            shadow(ui, 7, 4, "ATS Plugin Variables", 14, 0xffffff);
            let panel = view.panel.unwrap_or_default();
            if panel.is_empty() {
                shadow(ui, 4, 26, "No ATS plugin variables set.", 14, 0xffffff);
            }
            let rows = ((size[1] - 34) / 14).max(1) as usize;
            let columns = panel.len().div_ceil(rows).max(1) as i32;
            let stride = (w / columns).clamp(68, 126);
            for (i, value) in panel.iter().enumerate() {
                let x = 4 + (i / rows) as i32 * stride;
                let y = 24 + (i % rows) as i32 * 14;
                shadow(ui, x, y, &format!("{i:03} : {value}"), 12, 0xffffff);
            }
        } else if state.interface == Interface::Debug {
            let fps = fps.unwrap_or_default();
            ui.fill([0, 0, w, diagnostics_height], 0, 175);
            shadow(
                ui,
                7,
                0,
                &format!(
                    "{}   {:?}  {fps:.1} FPS",
                    crate::MODERNBVE_VERSION_DISPLAY,
                    view.mode
                ),
                14,
                0x94ffac,
            );
            for (i, line) in hud.diagnostics.iter().enumerate() {
                shadow(ui, 7, 18 * (i + 1) as i32, line, 14, 0xffffff);
            }
        }
        if normal && view.timetable && (!embedded || state.paper) {
            timetable(ui, route, sources, t, size, state);
        }
        if state.waiting_for_scenery {
            shadow(ui, 8, size[1] - 52, "Loading scenery…", 16, 0xffffff);
        }
        if state.pause {
            ui.fill([0, 0, w, size[1]], 0, 128);
            let text = skin.lang.get("menu.pause_title").unwrap_or("Pause");
            let width = ui.width(text, 28, false);
            shadow(ui, (w - width) / 2, size[1] / 2 - 14, text, 28, 0xffffff);
        }
        if state.menu != Menu::Hidden {
            menu(ui, skin, state, route, t, size);
        }
        state.console.draw(ui, size);
        Ok(ui)
    }
}

fn timetable(ui: &mut Ui, r: &Route, s: &Sources, t: &Train, [w, h]: [i32; 2], state: &State) {
    let current = r
        .stations
        .iter()
        .take_while(|s| s.position.0 <= t.position())
        .filter_map(|s| s.timetable)
        .last()
        .unwrap_or(0);
    if !state.paper
        && let Some(name) = r
            .settings
            .timetable_day
            .get(&current)
            .or_else(|| r.settings.timetable_night.get(&current))
    {
        let objects = s.route.as_deref().and_then(crate::assets::route_objects);
        for root in [s.train.as_deref(), objects.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Ok(v) = openbve_formats::vfs::AssetVfs::new(root)
                && let Ok(p) = v.file(Path::new("."), name)
                && let Some(img) = ui.bitmap(&p.0)
            {
                let sw = (img.width as i32).min(w);
                let sh = (img.height as i32) * sw / img.width.max(1) as i32;
                let y = -state.scroll.min((sh - h).max(0));
                ui.sprite([w - sw, y, sw, sh], img, u32::MAX);
                return;
            }
        }
    }
    let sw = w.min(355);
    let x = w - sw;
    let height = r.stations.len() as i32 * 23 + 33;
    let top = -state.scroll.min((height - h).max(0));
    ui.fill([x, 0, sw, height + top], 0xffffff, 240);
    for (i, st) in r.stations.iter().enumerate() {
        let y = top + i as i32 * 23 + 32;
        if y < 12 || y > h {
            continue;
        }
        ui.rect([x, y + 22, sw, 1], 0x9a9a9a);
        ui.push([x, y, sw - 153, 23]);
        ui.text(x + 5, y + 1, &st.name, 14, false, 0x151515);
        ui.pop();
        for (x, time) in [(w - 149, st.arrival), (w - 74, st.departure)] {
            if let Some(t) = time {
                ui.text(x, y + 1, &clock(t), 14, false, 0x141414);
            }
        }
    }
    for x in [x, w - 154, w - 79, w - 1] {
        ui.rect([x, 0, 1, height + top], 0);
    }
    ui.rect([x, 0, sw, 30], 0xeeeeee);
    ui.border([x, 0, sw, 30], 0);
    for (x, label) in [
        (x + 5, "Station"),
        (w - 149, "Arrival"),
        (w - 74, "Departure"),
    ] {
        ui.text(x, 5, label, 14, true, 0);
    }
}
fn menu(ui: &mut Ui, skin: &Skin, s: &State, r: &Route, t: &Train, [w, h]: [i32; 2]) {
    let tr = |key: &str, fallback: &str| {
        skin.lang
            .get(&format!("menu.{key}"))
            .unwrap_or(fallback)
            .to_owned()
    };
    let labels: Vec<_> = match s.menu {
        Menu::Main => [
            ("resume", "Resume"),
            ("jump", "Jump to station"),
            ("exit", "Exit to main menu"),
            ("customize_controls", "Customize controls"),
            ("options", "Options"),
            ("quit", "Quit"),
        ]
        .map(|(a, b)| {
            if a == "options" {
                skin.lang
                    .get("panel.options")
                    .unwrap_or(match skin.lang.code.as_str() {
                        "zh-TW" | "zh-HK" => "選項",
                        "ja-JP" => "設定",
                        _ => "Options",
                    })
                    .to_owned()
            } else {
                tr(a, b)
            }
        })
        .to_vec(),
        Menu::Controls => [tr("back", "Back"), tr("reset", "Reset to defaults")]
            .into_iter()
            .chain(s.commands.iter().cloned())
            .collect(),
        Menu::Assign => vec!["Press a key or Esc to cancel".to_owned()],
        Menu::Quit => vec![tr("quit_no", "No"), tr("quit_yes", "Yes")],
        Menu::Reset => vec![tr("back", "Back"), tr("reset", "Reset to defaults")],
        Menu::Jump => std::iter::once(tr("back", "Back"))
            .chain(stops(r, t).into_iter().map(|i| r.stations[i].name.clone()))
            .collect(),
        Menu::Errors => {
            let mut log: Vec<_> = s
                .audio_error
                .iter()
                .chain(s.temporal_error.iter())
                .chain(s.load_log.get().into_iter().flatten())
                .cloned()
                .collect();
            if log.is_empty() {
                log.push("0 errors, 0 warnings".to_owned());
            }
            log
        }
        _ => return,
    };
    let step = if s.menu == Menu::Errors { 23 } else { 32 };
    let rows = labels.len().min(((h - 64) / step).max(1) as usize);
    // Retain the visible range on hover. Recentring under a stationary
    // pointer would select another station on the following click.
    let start = s
        .menu_rows
        .get()
        .filter(|old| old.menu == s.menu && (old.start..old.start + rows).contains(&s.selected))
        .map_or_else(|| s.selected.saturating_sub(rows / 2), |old| old.start)
        .min(labels.len() - rows);
    let width = (labels
        .iter()
        .map(|l| ui.width(l, step - 10, false))
        .max()
        .unwrap_or(0)
        + 68)
        .min(w - 24);
    let x = (w - width) / 2;
    let y = (h - rows as i32 * step) / 2;
    s.menu_rows.set(Some(MenuRows {
        menu: s.menu,
        rect: [x, y, width, step * rows as i32],
        step,
        start,
        scale: ui.scale,
    }));
    ui.fill([0, 0, w, h], 0, 105);
    if s.menu == Menu::Quit {
        let text = tr("quit_question", "Do you really want to quit?");
        let tw = ui.width(&text, 20, false);
        shadow(ui, (w - tw) / 2, y - 44, &text, 20, 0xffffff);
    }
    ui.fill([x, y - 12, width, rows as i32 * step + 24], 0, 180);
    ui.push([x, y, width, h]);
    for (i, label) in labels.iter().skip(start).take(rows).enumerate() {
        let top = y + i as i32 * step;
        let active = s.selected == start + i;
        if active {
            ui.fill([x + 5, top, width - 10, step], 0x44689c, 213);
        }
        shadow(
            ui,
            x + 18,
            top + 2,
            label,
            step - 10,
            if active { 0xffff72 } else { 0xffffff },
        );
    }
    ui.pop();
}

#[test]
fn stopping_zone_bar_appears_at_platform_entry_not_mid_platform() -> Result<()> {
    let csv = "\
With Track
27850,.Curve 0
27875,.Sta MEF;08.0818;08.0848;0;-1
28099.5,.Stop 0;5;5
28400,.Curve 0
";
    let route = openbve_formats::route::parse_route(Path::new("mef.csv"), csv, 0)?;
    let dat =
        || openbve_formats::train::parse_train_dat("OPENBVE1000000\n#CAR\n18\n4\n18\n4\n20\n");
    let before = Train::new(dat()?, 27874.0, 0.0)?;
    // Just before stepping onto the platform edge (.Sta MEF at 27875): hidden.
    assert!(active_station(&route, &before, false).is_none());

    // The instant the train front steps onto the platform entry edge (27875, d = +224.5 m): visible!
    let at_entry = Train::new(dat()?, 27875.0, 0.0)?;
    let (st, _, d) = active_station(&route, &at_entry, false)
        .context("expected stop indicator upon entering platform")?;
    assert_eq!(st.name, "MEF");
    assert!((d - 224.5).abs() < 1e-3);
    // Expert mode suppresses the stopping bar (Overlays.HUD.cs:189).
    assert!(active_station(&route, &at_entry, true).is_none());

    // Early on the platform (d = +159.5 m, previously hidden by d < 100): still visible.
    let early = Train::new(dat()?, 27940.0, 0.0)?;
    assert!(active_station(&route, &early, false).is_some());

    // Once the entire train clears StationEndEvent (28099.5 + 5 + 25 = 28129.5): hidden.
    let past = Train::new(dat()?, 28129.5 + at_entry.length() + 1.0, 0.0)?;
    assert!(active_station(&route, &past, false).is_none());
    Ok(())
}

#[test]
fn menu_mouse_uses_drawn_dpi_and_visible_station_range() {
    let mut s = State {
        menu: Menu::Jump,
        ..Default::default()
    };
    let scale = crate::ui::ScaleChoice::Windows.resolve(1.5);
    s.menu_rows.set(Some(MenuRows {
        menu: Menu::Jump,
        rect: [100, 100, 200, 128],
        start: 9,
        step: 32,
        scale,
    }));
    assert!(s.point_menu([160., 200.]));
    assert_eq!(s.selected, 10);
    assert!(!s.point_menu([450., 200.]));
    s.menu = Menu::Main;
    assert!(!s.point_menu([160., 200.]));
}
