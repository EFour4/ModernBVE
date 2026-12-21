use super::*;

impl Form {
    pub(super) fn suggest(&mut self) {
        let [route, train] = &mut self.panes;
        let data = route.detail.as_ref();
        if let Some(path) = data.and_then(|d| d.default_train.clone()) {
            train.select_saved(path, &self.options, true);
        } else {
            train.clear_selection();
            if let Some(data) = data {
                train.error = format!(
                    "{} {}",
                    tr(&self.lang, "start.train_notfound", "Train unavailable"),
                    data.suggestion
                );
            }
        }
    }
    pub(super) fn scroll_list(&mut self, index: usize, delta: i32) {
        let p = &mut self.panes[index];
        let rows = (self.lists[index][3] / ROW).max(1) as usize;
        p.offset = p
            .offset
            .saturating_add_signed(delta as isize)
            .min(p.items().len().saturating_sub(rows));
    }
    pub(super) fn reset_map(&mut self) {
        self.zoom = 1.;
        self.pan = [0.; 2];
    }
    pub(super) fn zoom_by(&mut self, n: i32, mouse: bool) {
        let old = self.zoom;
        self.zoom = (old * 1.25f32.powi(n)).clamp(1., 20.);
        if self.zoom == 1. {
            self.reset_map();
            return;
        }
        let [x, y, w, h] = self.details[0];
        for (i, center) in [x + w / 2, y + h / 2].into_iter().enumerate() {
            let delta = if mouse {
                (self.widgets.pointer[i] - center) as f32
            } else {
                0.
            };
            self.pan[i] = delta + (self.pan[i] - delta) * (self.zoom / old);
        }
    }
    pub(super) fn start(&mut self, ui: &mut Ui, w: i32, h: i32) {
        let x = 168;
        let width = w - x - 8;
        // formMain_Resize derives both columns from labelStart.Left (7)
        // and the row spacing from the gap below the 32px title.
        let lh = (w - 160 - 3 * 7) / 2;
        let control_y = h - 64;
        let group_height = (control_y - 40 - 4 * 4) / 2 - 24 - 4;
        let train_y = 72 + group_height + 8;
        for (i, (key, top, y)) in [("route", 40, 72), ("train", train_y, train_y + 28)]
            .into_iter()
            .enumerate()
        {
            let title = tr(&self.lang, &format!("start.{key}"), key);
            bar(ui, [x, top, width, 24], title);
            let left = [x, y, lh, group_height];
            let right = [x + lh + 6, y, lh, group_height];
            group(
                ui,
                left,
                tr(&self.lang, &format!("start.{key}_selection"), "Selection"),
                SECTIONS[0].3,
            );
            self.browser(ui, i, [x + 8, y + 16, lh - 16, group_height - 24]);
            {
                group(
                    ui,
                    right,
                    tr(&self.lang, &format!("start.{key}_details"), "Details"),
                    SECTIONS[0].3,
                );
                self.detail(
                    ui,
                    i,
                    [right[0] + 8, y + 16, right[2] - 16, group_height - 24],
                );
            }
        }
        bar(
            ui,
            [x - 1, control_y, width + 1, 26],
            tr(&self.lang, "start.start", "Start"),
        );
        let row = h - 32;
        let mode = tr(&self.lang, "start.start_mode", "Mode of driving:");
        let len = 136;
        let label_width = ui.width(mode, 12, false).min(len - 5);
        label(
            ui,
            [x + len - label_width - 5, row, label_width + 1, 21],
            mode,
            false,
            INK,
        );
        let value = self.options.get("simulation", "mode").unwrap_or("Normal");
        let value = tr(
            &self.lang,
            &format!("mode.{}", value.to_ascii_lowercase()),
            value,
        );
        self.widgets.button(
            ui,
            [x + len, row, 144, 21],
            Hit::Mode,
            &format!("{value}   ▾"),
            true,
        );
        let ready = self
            .panes
            .iter()
            .all(|b| b.selected.is_some() && b.detail.is_some());
        self.widgets.button(
            ui,
            [w - 128, row, 120, 26],
            Hit::Start,
            tr(&self.lang, "start.start_start", "Start"),
            ready,
        );
        match self.popup {
            Some(Hit::History(i)) => {
                if let Some(([x, y, width, height], _)) = self
                    .widgets
                    .hits
                    .iter()
                    .find(|(_, hit)| *hit == Hit::Location(i))
                    .copied()
                {
                    let folders = self.panes[i].folders();
                    let top = (y + height).min(h - 19 * folders.len() as i32);
                    for (n, path) in folders.iter().enumerate() {
                        let row = [x, top + 19 * n as i32, width + 22, 19];
                        let selected = n == 0 || contains(row, self.widgets.pointer);
                        ui.rect(row, if selected { SELECT } else { 0xffffff });
                        label(
                            ui,
                            [row[0] + 3, row[1], row[2] - 5, 19],
                            &path.to_string_lossy(),
                            false,
                            if selected { 0xffffff } else { INK },
                        );
                        self.widgets.hit(row, Hit::Choice(n));
                    }
                }
            }
            Some(Hit::Signals) => {
                let [x, y, width, _] = self.details[0];
                let left = x + width / 3;
                let sets = crate::ui::signal_sets();
                for (n, name) in std::iter::once("")
                    .chain(sets.iter().map(|v| v.0.as_str()))
                    .enumerate()
                {
                    let row = [left, y + 25 + 17 * n as i32, width - width / 3 - 5, 17];
                    let over = contains(row, self.widgets.pointer);
                    ui.rect(row, if over { SELECT } else { 0xffffff });
                    label(ui, row, name, false, if over { 0xffffff } else { INK });
                    self.widgets.hit(row, Hit::Choice(n));
                }
                ui.border(
                    [
                        left,
                        y + 25,
                        width - width / 3 - 5,
                        (1 + sets.len() as i32) * 17,
                    ],
                    SELECT,
                );
            }
            Some(Hit::RouteHeading) => {
                let [x, y, width, _] = self.details[0];
                let left = x + width / 3;
                let total_w = width - width / 3 - 5;
                let w1 = total_w * 56 / 100 - 2;
                let choices = route_heading_choices(&self.lang);
                for (n, name) in choices.iter().enumerate() {
                    let row = [left, y + 50 + 17 * n as i32, w1, 17];
                    let over = contains(row, self.widgets.pointer);
                    ui.rect(row, if over { SELECT } else { 0xffffff });
                    label(ui, row, name, false, if over { 0xffffff } else { INK });
                    self.widgets.hit(row, Hit::Choice(n));
                }
                ui.border([left, y + 50, w1, choices.len() as i32 * 17], SELECT);
            }
            Some(Hit::RouteRegion) => {
                let [x, y, width, _] = self.details[0];
                let left = x + width / 3;
                let total_w = width - width / 3 - 5;
                let w1 = total_w * 56 / 100 - 2;
                let x2 = left + w1 + 4;
                let w2 = total_w - w1 - 4;
                let choices = route_region_choices(&self.lang);
                for (n, name) in choices.iter().enumerate() {
                    let row = [x2, y + 50 + 17 * n as i32, w2, 17];
                    let over = contains(row, self.widgets.pointer);
                    ui.rect(row, if over { SELECT } else { 0xffffff });
                    label(ui, row, name, false, if over { 0xffffff } else { INK });
                    self.widgets.hit(row, Hit::Choice(n));
                }
                ui.border([x2, y + 50, w2, choices.len() as i32 * 17], SELECT);
            }
            Some(Hit::Mode) => {
                for (n, value) in MODES.iter().enumerate() {
                    let name = tr(
                        &self.lang,
                        &format!("mode.{}", value.to_ascii_lowercase()),
                        value,
                    );
                    self.widgets.button(
                        ui,
                        [x + len, row - 72 + 24 * n as i32, 144, 24],
                        Hit::Choice(n),
                        name,
                        true,
                    );
                }
            }
            Some(Hit::Browser(i, 2)) => {
                let y = self.details[i][1];
                for (n, (name, _)) in ENCODINGS.iter().enumerate() {
                    let top = (y + 28 + if i == 0 { 25 } else { 0 })
                        .min(h - 8 - 24 * ENCODINGS.len() as i32);
                    self.widgets.button(
                        ui,
                        [w - 167, top + 24 * n as i32, 136, 24],
                        Hit::Choice(n),
                        name,
                        true,
                    );
                }
            }
            _ => {}
        }
    }
    fn browser(&mut self, ui: &mut Ui, index: usize, r: Rect) {
        let [x, y, w, h] = r;
        let p = &self.panes[index];
        let key = if index == 0 { "route" } else { "train" };
        let mut tabs = vec![
            tr(&self.lang, &format!("start.{key}_browse"), "Browse"),
            tr(
                &self.lang,
                &format!("start.{key}_recently"),
                "Recently used",
            ),
        ];
        if index == 1 {
            tabs.push(tr(&self.lang, "start.train_default", "Route default"));
        }
        tabs.push(tr(&self.lang, "packages.list", "Installed Packages"));
        let ids: &[usize] = if index == 1 {
            &[0, 1, 3, 4]
        } else {
            &[0, 1, 4]
        };
        let selected = ids.iter().position(|&i| i == p.tab).unwrap_or(0);
        self.widgets
            .tabs(ui, r, &tabs, selected, |n| Hit::Browser(index, ids[n]));
        if p.tab == 4 {
            self.lists[index] = [0; 4];
            // Packages are read-only in this build. Offer the corresponding content root.
            let row = [x + 6, y + 29, w - 12, 24];
            if contains(row, self.widgets.pointer) {
                ui.rect(row, 0xe3f0fd);
            }
            ui.image(&menu("icon_folder"), [x + 9, y + 33, 16, 16]);
            label(
                ui,
                [x + 30, y + 29, w - 40, 24],
                &p.root.display().to_string(),
                false,
                INK,
            );
            self.widgets.hit(row, Hit::Root(index));
            return;
        }
        if index == 1 && p.tab == 3 {
            self.lists[index] = [0; 4];
            let x = x + 12;
            let y = y + 30;
            self.widgets.hit([x, y, w - 24, 23], Hit::UseDefault);
            sunken(ui, [x, y + 3, 14, 14]);
            if self.default_train {
                ui.line([x + 2, y + 9], [x + 6, y + 14], SELECT);
                ui.line([x + 6, y + 14], [x + 12, y + 5], SELECT);
            }
            let caption = tr(
                &self.lang,
                "start.train_usedefault",
                "Use the train suggested by the route",
            );
            let caption = match self.panes[0].detail.as_ref() {
                Some(data) if !data.suggestion.is_empty() => {
                    format!("{caption} ({})", data.suggestion)
                }
                _ => caption.to_owned(),
            };
            paragraph(ui, [x + 19, y + 3, w - 43, h - 36], &caption, 0);
            return;
        }
        let x = x + 8;
        let w = w - 16;
        let h = h - 6;
        let top = if p.tab == 0 {
            self.location_bar(ui, index, [x + 4, y + 27, w - 9, 23]);
            y + 53
        } else {
            y + 26
        };
        sunken(ui, [x + 3, top, w - 6, y + h - top - 3]);
        let top = top + 2;
        self.lists[index] = [x + 5, top, w - 10, y + h - top - 5];
        if !self.panes[index].loading || self.panes[index].tab != 0 {
            self.scroll_list(index, 0);
        }
        let p = &self.panes[index];
        let visible = (self.lists[index][3] / ROW).max(1) as usize;
        let items = p.items();
        let overflow = items.len() > visible;
        let list_w = w - if overflow { 26 } else { 10 };
        let icons = [
            menu("icon_parent"),
            menu("icon_folder"),
            menu(if index == 0 {
                "icon_route"
            } else {
                "icon_train"
            }),
        ];
        for (n, item) in items.iter().enumerate().skip(p.offset).take(visible) {
            let y = top + ((n - p.offset) as i32) * ROW;
            let row = [x + 5, y, list_w, ROW];
            let selected = p
                .highlighted
                .map_or_else(|| p.selected.as_ref() == Some(&item.path), |j| j == n);
            if selected {
                let highlight = (ui.width(&item.name, 12, false) + 3).min(list_w - 19);
                ui.rect([x + 24, y, highlight, ROW], SELECT);
            } else if contains(row, self.widgets.pointer) {
                ui.rect(row, 0xe3f0fd);
            }
            let icon = if item.name == ".." {
                0
            } else if item.folder {
                1
            } else {
                2
            };
            ui.image(&icons[icon], [x + 5, y, 16, 16]);
            label(
                ui,
                [x + 25, y, list_w - 25, ROW],
                &item.name,
                false,
                if selected { WHITE } else { INK },
            );
            self.widgets.hit(row, Hit::Item(index, n));
        }
        if items.is_empty() {
            let msg = if p.tab == 0 && p.loading {
                "…"
            } else if p.tab != 0 || p.scan_error.is_empty() {
                "—"
            } else {
                &p.scan_error
            };
            paragraph(ui, [x + 8, top + 4, w - 16, y + h - top - 8], msg, 0);
        }
        if overflow {
            let len = y + h - top - 5;
            let vx = x + w - 21;
            ui.rect([vx, top, 16, len], FACE);
            self.widgets
                .button(ui, [vx, top, 16, 16], Hit::Scroll(index, -1), "▴", true);
            self.widgets.button(
                ui,
                [vx, top + len - 16, 16, 16],
                Hit::Scroll(index, 1),
                "▾",
                true,
            );
            let size = ((len - 32) * visible as i32 / items.len() as i32).max(8);
            let from = (len - 32 - size) * p.offset as i32 / (items.len() - visible) as i32;
            ui.rect([vx + 2, top + 16 + from, 12, size], EDGE);
            self.widgets.hit(
                [vx, top + 16, 16, from],
                Hit::Scroll(index, -(visible as i32)),
            );
            self.widgets.hit(
                [vx, top + 16 + from + size, 16, len - 32 - from - size],
                Hit::Scroll(index, visible as i32),
            );
        }
    }
    fn detail(&mut self, ui: &mut Ui, index: usize, r: Rect) {
        let [x, y, w, h] = r;
        let p = &self.panes[index];
        let key = if index == 0 { "route" } else { "train" };
        let desc = tr(
            &self.lang,
            &format!("start.{key}_description"),
            "Description",
        );
        let settings = tr(&self.lang, &format!("start.{key}_settings"), "Settings");
        let route_tabs = [
            desc,
            tr(&self.lang, "start.route_map", "Map"),
            tr(&self.lang, "start.route_gradient", "Gradient profile"),
            settings,
        ];
        let train_tabs = [desc, settings];
        let (tabs, ids): (&[&str], &[usize]) = if index == 0 {
            (&route_tabs, &[0, 2, 3, 4])
        } else {
            (&train_tabs, &[0, 4])
        };
        let active = ids.iter().position(|&n| n == p.detail_tab).unwrap_or(0);
        self.widgets
            .tabs(ui, r, tabs, active, |n| Hit::Detail(index, ids[n]));
        let area = [x + 11, y + 30, w - 22, h - 40];
        self.details[index] = area;
        if p.detail_tab == 4 {
            let [ax, ay, aw, _ah] = area;
            let split = aw / 3;
            let left = ax + split;
            let width = aw - split - 5;
            let native = |key: &'static str| pages::term(&self.lang, key);
            if index == 0 {
                label(
                    ui,
                    [ax + 3, ay + 3, split - 6, 22],
                    native("defaultSignals"),
                    false,
                    INK,
                );
                let title = p
                    .selected
                    .as_deref()
                    .and_then(|path| self.options.signals_for(path))
                    .unwrap_or_default();
                self.widgets.button(
                    ui,
                    [left, ay + 3, width, 22],
                    Hit::Signals,
                    &format!("{title}   ▾"),
                    true,
                );
                label(
                    ui,
                    [ax + 3, ay + 28, split - 6, 22],
                    native("routeHeading"),
                    false,
                    INK,
                );
                let entry = p
                    .selected
                    .as_deref()
                    .map(|path| self.route_env.get_or_default(path))
                    .unwrap_or_default();
                let heading_label = if entry.use_route_light {
                    native("useRouteLight").to_string()
                } else {
                    format!("{:.0}°", entry.heading_deg)
                };
                let region_label = match openbve_math::RegionPreset::from_coords(
                    entry.latitude,
                    entry.longitude,
                ) {
                    openbve_math::RegionPreset::HongKong => native("regionHK"),
                    openbve_math::RegionPreset::Tokyo => native("regionTYO"),
                    openbve_math::RegionPreset::Taipei => native("regionTPE"),
                    openbve_math::RegionPreset::London => native("regionLON"),
                    openbve_math::RegionPreset::Custom { .. } => native("preset5"),
                };
                let w1 = width * 56 / 100 - 2;
                let w2 = width - w1 - 4;
                self.widgets.button(
                    ui,
                    [left, ay + 28, w1, 22],
                    Hit::RouteHeading,
                    &format!("{heading_label} ▾"),
                    true,
                );
                self.widgets.button(
                    ui,
                    [left + w1 + 4, ay + 28, w2, 22],
                    Hit::RouteRegion,
                    &format!("{region_label} ▾"),
                    true,
                );
            } else {
                let row = [left, ay + 54, width, 21];
                pages::check(
                    ui,
                    row,
                    native("reverseConsist"),
                    self.reverse_consist,
                    true,
                );
                self.widgets.hit(row, Hit::Reverse);
            }
            let offset = if index == 0 { 50 } else { 0 };
            let ay = ay + offset;
            label(
                ui,
                [ax + 3, ay + 3, split - 6, 22],
                tr(
                    &self.lang,
                    &format!("start.{key}_settings_encoding"),
                    "Encoding:",
                ),
                false,
                INK,
            );
            self.widgets.button(
                ui,
                [left, ay + 3, width, 22],
                Hit::Browser(index, 2),
                &format!("{}   ▾", ENCODINGS[p.encoding].0),
                true,
            );
            for (n, (title, choice)) in [("Latin-1", 6), ("Shift_JIS", 2), ("Big5", 3)]
                .into_iter()
                .enumerate()
            {
                self.widgets.button(
                    ui,
                    [left + n as i32 * (width / 3), ay + 28, width / 3 - 1, 23],
                    Hit::Encoding(index, choice),
                    title,
                    true,
                );
            }
            let preview_top = ay + 54;
            let preview_h = (area[1] + area[3] - preview_top - 4).max(24);
            label(
                ui,
                [ax + 3, preview_top, split - 6, 22],
                tr(
                    &self.lang,
                    &format!("start.{key}_settings_encoding_preview"),
                    "Preview:",
                ),
                false,
                INK,
            );
            let preview_rect = [left, preview_top, width, preview_h];
            let preview = self.info_text(index).to_owned();
            let pointer = self.widgets.pointer;
            self.info_boxes[index].draw(
                ui,
                preview_rect,
                &preview,
                pointer,
                text::TextBoxStyle::INFO,
            );
            self.widgets.hit(preview_rect, Hit::Info(index));
            return;
        }
        let Some(data) = &p.detail else {
            if !p.error.is_empty() {
                let side = (area[2] / 2 + 8).min(area[3]);
                ui.image(
                    &menu(&format!("{key}_error")),
                    [area[0], area[1] + (area[3] - side) / 2, side, side],
                );
                let err_rect = [area[0] + side + 3, area[1], area[2] - side - 3, area[3]];
                let err_text = self.panes[index].error.clone();
                let pointer = self.widgets.pointer;
                self.info_boxes[index].draw(
                    ui,
                    err_rect,
                    &err_text,
                    pointer,
                    text::TextBoxStyle::INFO,
                );
                self.widgets.hit(err_rect, Hit::Info(index));
            } else {
                let side = (area[3] - 10).min(128);
                let icon = if p.selected.is_some() {
                    "loading"
                } else {
                    "please_select"
                };
                ui.image(
                    &menu(icon),
                    [
                        x + (w - side) / 2,
                        area[1] + (area[3] - side) / 2,
                        side,
                        side,
                    ],
                );
            }
            return;
        };
        if matches!(p.detail_tab, 2 | 3) {
            if let Some(ill) = &data.illustrations {
                let chart = [area[0], area[1], area[2], area[3] - 26];
                self.widgets.hit(chart, Hit::Map);
                self.chart(ui, chart, ill, p.detail_tab == 3);
                for (n, t) in [(-1, "−"), (1, "+"), (0, "1:1")] {
                    let dx = match n {
                        -1 => 0,
                        1 => 26,
                        _ => 52,
                    };
                    self.widgets.button(
                        ui,
                        [x + 5 + dx, y + h - 26, if n == 0 { 36 } else { 24 }, 22],
                        Hit::Zoom(n),
                        t,
                        true,
                    );
                }
            }
            return;
        }
        let [ax, ay, aw, ah] = area;
        let iw = (aw / 2 + 8).min(aw - 60);
        if let Some(im) = &data.image {
            let scale = (iw as f32 / im.width() as f32).min(ah as f32 / im.height() as f32);
            let (dw, dh) = (
                (im.width() as f32 * scale) as i32,
                (im.height() as f32 * scale) as i32,
            );
            let drawn = [ax + (iw - dw) / 2, ay + (ah - dh) / 2, dw, dh];
            ui.rgba(im, drawn);
            self.widgets.hit([ax, ay, iw, ah], Hit::ImagePreview(index));
        } else {
            let side = iw.min(ah);
            ui.image(
                &menu(&format!("{key}_unknown")),
                [ax + (iw - side) / 2, ay + (ah - side) / 2, side, side],
            );
        }
        if p.detail_tab == 0 {
            let desc_rect = [ax + iw + 3, ay, aw - iw - 3, ah];
            let desc_text = data.text.clone();
            let pointer = self.widgets.pointer;
            self.info_boxes[index].draw(
                ui,
                desc_rect,
                &desc_text,
                pointer,
                text::TextBoxStyle::INFO,
            );
            self.widgets.hit(desc_rect, Hit::Info(index));
        }
    }

    fn chart(&self, ui: &mut Ui, area: Rect, ill: &Illustrations, gradient: bool) {
        let [x, y, w, h] = area;
        let shape = if gradient { &ill.gradient } else { &ill.map };
        let project = |[u, v]: [f32; 2]| {
            let sx = (w - 14) as f32 / 800.;
            let sy = (h - 14) as f32 / 450.;
            let size = if gradient { [sx, sy] } else { [sx.min(sy); 2] };
            [
                x + w / 2 + ((u - 400.) * self.zoom * size[0] + self.pan[0]) as i32,
                y + h / 2 + ((v - 225.) * self.zoom * size[1] + self.pan[1]) as i32,
            ]
        };
        let mut nearest = f32::INFINITY;
        let mut hover = 0;
        let mut previous: Option<[i32; 2]> = None;
        ui.push(area);
        for (i, &v) in shape.iter().enumerate() {
            let point = project(v);
            let distance = ((point[0] - self.widgets.pointer[0]) as f32)
                .hypot((point[1] - self.widgets.pointer[1]) as f32);
            if distance < nearest {
                nearest = distance;
                hover = i;
            }
            if let Some(last) = previous
                && last != point
            {
                if gradient {
                    for column in last[0].max(x)..point[0].min(x + w) {
                        let top = last[1]
                            + (point[1] - last[1]) * (column - last[0]) / (point[0] - last[0]);
                        if top < y + h {
                            ui.rect([column, top, 1, y + h - top], 0xd2b48c);
                        }
                    }
                }
                ui.line(last, point, INK);
                if !gradient {
                    ui.line([last[0] + 1, last[1]], [point[0] + 1, point[1]], INK);
                }
            }
            previous = Some(point);
        }
        if gradient {
            // RouteManager2/Illustrations/RouteMap.cs:638-687.
            let mut edge = x;
            for (index, &coord) in shape.iter().enumerate() {
                let [u, v] = project(coord);
                if u < edge || u + 38 > x + w {
                    continue;
                }
                let distance = format!("{:.0}m", ill.distances[index]);
                let height = format!("{:.0}m", ill.elevations[index]);
                ui.text(u, y + h - 14, &distance, 11, false, INK);
                if v + 28 < y + h && v > y {
                    ui.text(u, v + 2, &height, 11, false, INK);
                    ui.line([u, v + 14], [u, y + h - 16], EDGE);
                }
                edge = u + 58;
            }
        }
        let dots = ill
            .stations
            .iter()
            .map(|s| project(if gradient { s.gradient } else { s.map }))
            .collect::<Vec<_>>();
        let mut labels = Vec::<(Rect, &str)>::new();
        for station in &ill.stations {
            let [u, v] = project(if gradient {
                station.gradient
            } else {
                station.map
            });
            if !contains(area, [u, v]) {
                continue;
            }
            let fill = if station.player_stops {
                0x87ceeb
            } else {
                0xd3d3d3
            };
            let width = ui.width(&station.name, 12, false) + 6;
            let mut placed = None;
            'place: for n in [0, -1, 1, -2, 2, -3, 3, -4, 4] {
                let top = if gradient {
                    y + 3 + n * 18
                } else {
                    v - 8 + n * 18
                };
                if top < y || top + 16 > y + h {
                    continue;
                }
                let sides = if gradient {
                    [u - width / 2, u + 5, u - width - 5]
                } else {
                    [u + 8, u - width - 8, u - width / 2]
                };
                for left in sides {
                    if left < x || left + width > x + w {
                        continue;
                    }
                    if labels.iter().any(|&([a, b, c, d], _)| {
                        a < left + width + 2 && a + c + 2 > left && b < top + 17 && b + d + 1 > top
                    }) {
                        continue;
                    }
                    if dots.iter().any(|&[a, b]| {
                        a + 5 >= left && a - 5 < left + width && b + 5 >= top && b - 5 < top + 16
                    }) {
                        continue;
                    }
                    placed = Some([left, top, width, 16]);
                    break 'place;
                }
            }
            if let Some(r) = placed {
                let anchor = u.clamp(r[0], r[0] + width);
                ui.line([u, v], [anchor, r[1] + 8], EDGE);
                labels.push((r, &station.name));
            }
            for off in -4i32..=4 {
                let dx = (16. - (off * off) as f32).sqrt().round() as i32;
                ui.rect([u - dx, v + off, 2 * dx + 1, 1], INK);
                if dx > 0 {
                    ui.rect([u - dx + 1, v + off, 2 * dx - 1, 1], fill);
                }
            }
        }
        for (r, name) in labels {
            ui.rect(r, WHITE);
            ui.border(r, EDGE);
            ui.text(r[0] + 3, r[1] + 1, name, 12, false, INK);
        }
        ui.pop();
        let mut info = format!("{:.0}%", self.zoom * 100.);
        if contains(area, self.widgets.pointer) && !shape.is_empty() {
            info.push_str(&format!(
                "    {:.0} m    {:+.1}‰    R {:.0} m",
                ill.distances[hover], ill.permille[hover], ill.radii[hover]
            ));
        }
        label(ui, [x + 96, y + h + 2, w - 98, 22], &info, false, INK);
    }
}

pub(super) fn paragraph(ui: &mut Ui, [x, y, w, h]: Rect, text: &str, scroll: usize) {
    ui.push([x, y, w, h]);
    let mut lines = vec![];
    for source in text.lines() {
        let mut line = String::new();
        let mut width = 0;
        for word in source.split_inclusive(char::is_whitespace) {
            let length = ui.width(word, 13, false);
            if length <= w {
                if width + length > w && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    width = 0;
                }
                line.push_str(word);
                width += length;
            } else {
                for c in word.chars() {
                    let advance = ui.width(c.encode_utf8(&mut [0; 4]), 13, false);
                    if width + advance > w {
                        lines.push(std::mem::take(&mut line));
                        width = 0;
                    }
                    line.push(c);
                    width += advance;
                }
            }
        }
        lines.push(line);
        if lines.len() > scroll + (h / 17) as usize + 1 {
            break;
        }
    }
    let count = (h / 17).max(1) as usize;
    let offset = scroll.min(lines.len().saturating_sub(count));
    for (n, line) in lines.iter().skip(offset).take(count).enumerate() {
        ui.text(x, y + n as i32 * 17, line, 13, false, INK);
    }
    ui.pop();
}

fn route_heading_choices(lang: &Language) -> Vec<String> {
    let use_route = pages::term(lang, "useRouteLight");
    match lang.code.as_str() {
        "zh-HK" | "zh-TW" => vec![
            use_route.into(),
            "北 (0°)".into(),
            "東北 (45°)".into(),
            "東 (90°)".into(),
            "東南 (135°)".into(),
            "南 (180°)".into(),
            "西南 (225°)".into(),
            "西 (270°)".into(),
            "西北 (315°)".into(),
        ],
        "ja-JP" => vec![
            use_route.into(),
            "北 (0°)".into(),
            "北東 (45°)".into(),
            "東 (90°)".into(),
            "南東 (135°)".into(),
            "南 (180°)".into(),
            "南西 (225°)".into(),
            "西 (270°)".into(),
            "北西 (315°)".into(),
        ],
        _ => vec![
            use_route.into(),
            "North (0°)".into(),
            "Northeast (45°)".into(),
            "East (90°)".into(),
            "Southeast (135°)".into(),
            "South (180°)".into(),
            "Southwest (225°)".into(),
            "West (270°)".into(),
            "Northwest (315°)".into(),
        ],
    }
}

fn route_region_choices(lang: &Language) -> Vec<String> {
    vec![
        format!("{} (22.3°N)", pages::term(lang, "regionHK")),
        format!("{} (35.7°N)", pages::term(lang, "regionTYO")),
        format!("{} (25.0°N)", pages::term(lang, "regionTPE")),
        format!("{} (51.5°N)", pages::term(lang, "regionLON")),
    ]
}
