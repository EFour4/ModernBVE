//! Reusable selectable multi-line text box and right-click context menu.
use super::*;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ContextAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ContextItem {
    pub action: ContextAction,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ContextMenu {
    pub origin: [i32; 2],
    pub items: Vec<ContextItem>,
}

impl ContextMenu {
    pub(crate) fn editable(has_selection: bool, has_text: bool, origin: [i32; 2]) -> Self {
        Self {
            origin,
            items: vec![
                ContextItem {
                    action: ContextAction::Cut,
                    enabled: has_selection,
                },
                ContextItem {
                    action: ContextAction::Copy,
                    enabled: has_selection,
                },
                ContextItem {
                    action: ContextAction::Paste,
                    enabled: true,
                },
                ContextItem {
                    action: ContextAction::SelectAll,
                    enabled: has_text,
                },
            ],
        }
    }

    pub(crate) fn read_only(has_selection: bool, has_text: bool, origin: [i32; 2]) -> Self {
        Self {
            origin,
            items: vec![
                ContextItem {
                    action: ContextAction::Copy,
                    enabled: has_selection,
                },
                ContextItem {
                    action: ContextAction::SelectAll,
                    enabled: has_text,
                },
            ],
        }
    }

    pub(crate) fn draw(
        &self,
        ui: &mut Ui,
        lang: &Language,
        viewport: [i32; 2],
        pointer: [i32; 2],
    ) -> Vec<(Rect, ContextAction)> {
        let row_h = 22;
        let pad_y = 3;
        let labels: Vec<&str> = self
            .items
            .iter()
            .map(|item| {
                let key = match item.action {
                    ContextAction::Cut => "ctx.cut",
                    ContextAction::Copy => "ctx.copy",
                    ContextAction::Paste => "ctx.paste",
                    ContextAction::SelectAll => "ctx.selectAll",
                };
                pages::term(lang, key)
            })
            .collect();
        let width = labels
            .iter()
            .map(|s| ui.width(s, 12, false) + 28)
            .max()
            .unwrap_or(110)
            .max(110);
        let height = self.items.len() as i32 * row_h + pad_y * 2;
        let x = self.origin[0].min(viewport[0] - width - 2).max(2);
        let y = self.origin[1].min(viewport[1] - height - 2).max(2);
        let box_rect = [x, y, width, height];
        ui.fill([x + 3, y + 3, width, height], INK, 48);
        ui.rect(box_rect, WHITE);
        ui.border(box_rect, EDGE);
        let mut hits = Vec::new();
        for (idx, (item, text)) in self.items.iter().zip(labels).enumerate() {
            let row = [x + 2, y + pad_y + idx as i32 * row_h, width - 4, row_h];
            let hot = item.enabled && contains(row, pointer);
            if hot {
                ui.rect(row, SELECT);
            }
            let color = if !item.enabled {
                0x909090
            } else if hot {
                WHITE
            } else {
                INK
            };
            label(
                ui,
                [row[0] + 10, row[1], row[2] - 16, row_h],
                text,
                false,
                color,
            );
            if item.enabled {
                hits.push((row, item.action));
            }
        }
        hits
    }
}

pub(crate) fn copy_text(clipboard: &mut Option<arboard::Clipboard>, text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if clipboard.is_none() {
        *clipboard = Some(arboard::Clipboard::new()?);
    }
    clipboard
        .as_mut()
        .context("Clipboard unavailable")?
        .set_text(text.to_owned())?;
    Ok(())
}

pub(crate) fn paste_text(clipboard: &mut Option<arboard::Clipboard>) -> Result<String> {
    if clipboard.is_none() {
        *clipboard = Some(arboard::Clipboard::new()?);
    }
    Ok(clipboard
        .as_mut()
        .context("Clipboard unavailable")?
        .get_text()?)
}

pub(crate) fn nearest_stop(stops: &[(i32, usize)], x: i32) -> Option<usize> {
    stops
        .iter()
        .min_by_key(|(sx, _)| (sx - x).abs())
        .map(|(_, pos)| *pos)
}

fn clamp_char(text: &str, mut pos: usize) -> usize {
    pos = pos.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn char_class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

pub(crate) fn word_bounds(text: &str, pos: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }
    let pos = clamp_char(text, pos);
    let anchor = if pos == text.len() {
        text.char_indices().next_back().map_or(0, |(i, _)| i)
    } else {
        pos
    };
    let Some(pivot) = text[anchor..].chars().next() else {
        return (0, 0);
    };
    let kind = char_class(pivot);
    let mut start = anchor;
    for (i, c) in text[..anchor].char_indices().rev() {
        if char_class(c) != kind {
            break;
        }
        start = i;
    }
    let mut end = anchor + pivot.len_utf8();
    for (rel, c) in text[end..].char_indices() {
        if char_class(c) != kind {
            break;
        }
        end = anchor + pivot.len_utf8() + rel + c.len_utf8();
    }
    (start, end)
}

fn fingerprint(text: &str) -> (usize, u64) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (text.len(), h)
}

struct WrappedLine {
    range: Range<usize>,
    stops: Vec<(i32, usize)>,
}

#[derive(Clone, Copy, Default)]
struct ScrollbarLayout {
    up: Rect,
    down: Rect,
    thumb: Rect,
    track: Rect,
    travel: i32,
}

#[derive(Clone, Copy)]
pub(crate) struct TextBoxStyle {
    pub font: i32,
    pub stride: i32,
    pub sunken: bool,
    pub bg: u32,
}

impl TextBoxStyle {
    pub(crate) const INFO: Self = Self {
        font: 13,
        stride: 17,
        sunken: true,
        bg: WHITE,
    };
    pub(crate) const ABOUT_DESC: Self = Self {
        font: 12,
        stride: 16,
        sunken: false,
        bg: FACE,
    };
    pub(crate) const ABOUT_LICENSES: Self = Self {
        font: 12,
        stride: 16,
        sunken: true,
        bg: WHITE,
    };
}

#[derive(Default)]
pub(crate) struct SelectableText {
    lines: Vec<WrappedLine>,
    cache_key: ((usize, u64), i32, i32, i32, i32, i32),
    text_rect: Rect,
    box_rect: Rect,
    scrollbar: Option<ScrollbarLayout>,
    visible: usize,
    stride: i32,
    pub scroll: usize,
    anchor: usize,
    cursor: usize,
    pub dragging: bool,
    thumb_drag: Option<(i32, usize, i32, usize)>,
    source_id: (usize, u64),
}

impl SelectableText {
    pub(crate) fn reset(&mut self) {
        self.scroll = 0;
        self.anchor = 0;
        self.cursor = 0;
        self.dragging = false;
        self.thumb_drag = None;
    }

    pub(crate) fn clear_selection(&mut self) {
        self.anchor = self.cursor;
        self.dragging = false;
    }

    pub(crate) fn sync_source(&mut self, text: &str) {
        let id = fingerprint(text);
        if self.source_id != id {
            self.source_id = id;
            self.reset();
            self.lines.clear();
            self.cache_key = Default::default();
        }
    }

    pub(crate) fn selection(&self, text: &str) -> Range<usize> {
        let a = clamp_char(text, self.anchor);
        let b = clamp_char(text, self.cursor);
        a.min(b)..a.max(b)
    }

    pub(crate) fn has_selection(&self, text: &str) -> bool {
        !self.selection(text).is_empty()
    }

    pub(crate) fn selected_text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.selection(text)]
    }

    pub(crate) fn select_all(&mut self, text: &str) {
        self.sync_source(text);
        self.anchor = 0;
        self.cursor = text.len();
        self.dragging = false;
    }

    pub(crate) fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(self.visible.max(1))
    }

    pub(crate) fn wheel(&mut self, lines: i32) {
        let delta = lines.clamp(-10, 10);
        self.scroll = self
            .scroll
            .saturating_add_signed((-3 * delta) as isize)
            .min(self.max_scroll());
    }

    pub(crate) fn release(&mut self) {
        self.dragging = false;
        self.thumb_drag = None;
    }

    fn hit_offset(&self, [px, py]: [i32; 2], text: &str) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let stride = self.stride.max(1);
        let rel = (py - self.text_rect[1]).div_euclid(stride);
        let idx = if rel < 0 {
            self.scroll.saturating_sub((-rel) as usize)
        } else {
            (self.scroll + rel as usize).min(self.lines.len() - 1)
        };
        let line = &self.lines[idx];
        let pos = nearest_stop(&line.stops, px).unwrap_or(line.range.start);
        clamp_char(text, pos)
    }

    pub(crate) fn mouse_down(
        &mut self,
        pos: [i32; 2],
        double: bool,
        shift: bool,
        text: &str,
    ) -> bool {
        self.sync_source(text);
        if !contains(self.box_rect, pos) {
            return false;
        }
        if let Some(sb) = self.scrollbar {
            let max = self.max_scroll();
            if contains(sb.up, pos) {
                self.scroll = self.scroll.saturating_sub(1);
                return true;
            }
            if contains(sb.down, pos) {
                self.scroll = (self.scroll + 1).min(max);
                return true;
            }
            if contains(sb.thumb, pos) {
                self.thumb_drag = Some((pos[1], self.scroll, sb.travel.max(1), max));
                return true;
            }
            if contains(sb.track, pos) {
                let page = self.visible.max(1);
                if pos[1] < sb.thumb[1] {
                    self.scroll = self.scroll.saturating_sub(page);
                } else {
                    self.scroll = (self.scroll + page).min(max);
                }
                return true;
            }
        }
        let offset = self.hit_offset(pos, text);
        if double {
            let (a, b) = word_bounds(text, offset);
            self.anchor = a;
            self.cursor = b;
            self.dragging = false;
        } else if shift {
            self.cursor = offset;
            self.dragging = true;
        } else {
            self.anchor = offset;
            self.cursor = offset;
            self.dragging = true;
        }
        true
    }

    pub(crate) fn mouse_move(&mut self, pos: [i32; 2], text: &str) {
        if let Some((start_y, start_scroll, travel, max)) = self.thumb_drag {
            let delta = ((pos[1] - start_y) as i64 * max as i64) / i64::from(travel.max(1));
            self.scroll = (start_scroll as i64 + delta).clamp(0, max as i64) as usize;
            return;
        }
        if !self.dragging {
            return;
        }
        self.sync_source(text);
        if pos[1] < self.text_rect[1] && self.scroll > 0 {
            self.scroll -= 1;
        } else if pos[1] >= self.text_rect[1] + self.text_rect[3] && self.scroll < self.max_scroll()
        {
            self.scroll += 1;
        }
        self.cursor = self.hit_offset(pos, text);
    }

    fn wrap_lines(ui: &mut Ui, text: &str, x: i32, width: i32, font: i32) -> Vec<WrappedLine> {
        let mut out = Vec::new();
        let width = width.max(8);
        let bytes = text.as_bytes();
        let mut line_start = 0;
        loop {
            let nl = text[line_start..].find('\n').map(|o| line_start + o);
            let raw_end = nl.unwrap_or(text.len());
            let vis_end = if raw_end > line_start && bytes[raw_end - 1] == b'\r' {
                raw_end - 1
            } else {
                raw_end
            };
            let source = &text[line_start..vis_end];
            if source.is_empty() {
                out.push(WrappedLine {
                    range: line_start..line_start,
                    stops: vec![(x, line_start)],
                });
            } else {
                let mut seg_start = line_start;
                let mut seg_end = line_start;
                let mut cur_w = 0;
                let mut offset = line_start;
                for word in source.split_inclusive(char::is_whitespace) {
                    let word_w = ui.width(word, font, false);
                    if word_w <= width {
                        if cur_w + word_w > width && seg_end > seg_start {
                            out.push(make_line(ui, text, seg_start..seg_end, x, font));
                            seg_start = offset;
                            cur_w = 0;
                        }
                        seg_end = offset + word.len();
                        cur_w += word_w;
                    } else {
                        for (rel, ch) in word.char_indices() {
                            let abs = offset + rel;
                            let adv = ui.width(ch.encode_utf8(&mut [0; 4]), font, false);
                            if cur_w + adv > width && seg_end > seg_start {
                                out.push(make_line(ui, text, seg_start..seg_end, x, font));
                                seg_start = abs;
                                cur_w = 0;
                            }
                            seg_end = abs + ch.len_utf8();
                            cur_w += adv;
                        }
                    }
                    offset += word.len();
                }
                if seg_end > seg_start || seg_start == line_start {
                    out.push(make_line(ui, text, seg_start..seg_end, x, font));
                }
            }
            match nl {
                Some(pos) => line_start = pos + 1,
                None => break,
            }
        }
        out
    }

    pub(crate) fn draw(
        &mut self,
        ui: &mut Ui,
        box_rect: Rect,
        text: &str,
        pointer: [i32; 2],
        style: TextBoxStyle,
    ) {
        let TextBoxStyle {
            font,
            stride,
            sunken: sunken_frame,
            bg,
        } = style;
        self.sync_source(text);
        self.box_rect = box_rect;
        self.stride = stride.max(1);
        let [bx, by, bw, bh] = box_rect;
        if sunken_frame {
            sunken(ui, box_rect);
            if bg != WHITE {
                ui.rect([bx + 2, by + 2, (bw - 4).max(0), (bh - 4).max(0)], bg);
            }
        } else {
            ui.rect(box_rect, bg);
        }
        let pad_x = if sunken_frame { 4 } else { 2 };
        let pad_y = if sunken_frame { 3 } else { 1 };
        let inner_x = bx + pad_x;
        let inner_y = by + pad_y;
        let inner_h = (bh - pad_y * 2).max(stride);
        let full_w = (bw - pad_x * 2).max(12);
        let visible = (inner_h / stride).max(1) as usize;
        self.visible = visible;
        let scale_key = ui.scale.physical(1024);
        let key = (self.source_id, inner_x, full_w, inner_h, font, scale_key);
        if self.cache_key != key {
            let mut lines = Self::wrap_lines(ui, text, inner_x, full_w, font);
            if lines.len() > visible && full_w > 28 {
                lines = Self::wrap_lines(ui, text, inner_x, full_w - 17, font);
            }
            self.lines = lines;
            self.cache_key = key;
        }
        let overflow = self.lines.len() > visible && full_w > 28;
        let text_w = if overflow { full_w - 17 } else { full_w };
        self.text_rect = [inner_x, inner_y, text_w, inner_h];
        let max_scroll = self.max_scroll();
        self.scroll = self.scroll.min(max_scroll);

        let sel = self.selection(text);
        ui.push(self.text_rect);
        for (row, line) in self
            .lines
            .iter()
            .skip(self.scroll)
            .take(visible)
            .enumerate()
        {
            let ly = inner_y + row as i32 * stride;
            let hi_start = sel.start.max(line.range.start);
            let hi_end = sel.end.min(line.range.end);
            let spans_past_eol = !sel.is_empty()
                && sel.start <= line.range.end
                && sel.end > line.range.end
                && line.range.end < text.len();
            if hi_start < hi_end || spans_past_eol {
                let x0 = stop_x(&line.stops, hi_start).unwrap_or(inner_x);
                let mut x1 = stop_x(&line.stops, hi_end).unwrap_or(x0);
                if spans_past_eol {
                    x1 += 4;
                }
                if x1 > x0 {
                    ui.rect([x0, ly, x1 - x0, stride], SELECT);
                }
                if hi_start > line.range.start {
                    ui.text(
                        inner_x,
                        ly,
                        &text[line.range.start..hi_start],
                        font,
                        false,
                        INK,
                    );
                }
                if hi_start < hi_end {
                    ui.text(x0, ly, &text[hi_start..hi_end], font, false, WHITE);
                }
                if hi_end < line.range.end {
                    let x_after = stop_x(&line.stops, hi_end).unwrap_or(x1);
                    ui.text(x_after, ly, &text[hi_end..line.range.end], font, false, INK);
                }
            } else if !line.range.is_empty() {
                ui.text(inner_x, ly, &text[line.range.clone()], font, false, INK);
            }
        }
        ui.pop();

        if overflow {
            let inset = if sunken_frame { 2 } else { 0 };
            let vx = bx + bw - inset - 16;
            let top = by + inset;
            let len = (bh - inset * 2).max(32);
            let up = [vx, top, 16, 16];
            let down = [vx, top + len - 16, 16, 16];
            let track = [vx, top + 16, 16, (len - 32).max(0)];
            ui.rect([vx, top, 16, len], FACE);
            draw_scroll_arrow(ui, up, "▴", contains(up, pointer));
            draw_scroll_arrow(ui, down, "▾", contains(down, pointer));
            let thumb_h = ((track[3] * visible as i32) / self.lines.len().max(1) as i32)
                .clamp(12, track[3].max(12));
            let travel = (track[3] - thumb_h).max(0);
            let thumb_y = if max_scroll > 0 {
                track[1] + (travel * self.scroll as i32) / max_scroll as i32
            } else {
                track[1]
            };
            let thumb = [vx + 2, thumb_y, 12, thumb_h];
            let thumb_color = if self.thumb_drag.is_some() || contains(thumb, pointer) {
                0x808080
            } else {
                EDGE
            };
            ui.rect(thumb, thumb_color);
            self.scrollbar = Some(ScrollbarLayout {
                up,
                down,
                thumb,
                track,
                travel,
            });
        } else {
            self.scrollbar = None;
        }
    }

    #[cfg(test)]
    pub(crate) fn line_stop(&self, line_index: usize, char_index: usize) -> Option<(i32, usize)> {
        self.lines.get(line_index)?.stops.get(char_index).copied()
    }

    #[cfg(test)]
    pub(crate) fn row_y(&self, visible_row: usize) -> i32 {
        self.text_rect[1] + visible_row as i32 * self.stride + self.stride / 2
    }
}

fn make_line(ui: &mut Ui, text: &str, range: Range<usize>, x: i32, font: i32) -> WrappedLine {
    let base = range.start;
    let stops = ui
        .text_stops(x, &text[range.clone()], font, false)
        .map(|(sx, rel)| (sx, base + rel))
        .collect();
    WrappedLine { range, stops }
}

fn stop_x(stops: &[(i32, usize)], offset: usize) -> Option<i32> {
    stops
        .binary_search_by_key(&offset, |(_, pos)| *pos)
        .ok()
        .map(|idx| stops[idx].0)
        .or_else(|| {
            stops
                .iter()
                .min_by_key(|(_, pos)| pos.abs_diff(offset))
                .map(|(sx, _)| *sx)
        })
}

fn draw_scroll_arrow(ui: &mut Ui, r: Rect, glyph: &str, hot: bool) {
    ui.rect(r, if hot { 0xe5f1fb } else { FACE });
    ui.border(r, if hot { SELECT } else { EDGE });
    let pad = ((r[2] - ui.width(glyph, 11, false)) / 2).max(1);
    label(ui, [r[0] + pad, r[1], r[2] - pad, r[3]], glyph, false, INK);
}
