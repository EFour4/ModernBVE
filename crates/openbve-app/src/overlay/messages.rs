//! GameWindow.cs:999, TrainManager/Train/Station.cs and Overlays.GameMessages.cs.
use super::{HudElement, Language, Ui, align, clock};
use openbve_formats::route::StationType;
use openbve_sim::{StationState, StopRecord};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Missing,
    Load,
    Arrival,
    Countdown,
    Depart,
    Notice,
    Camera,
    Restriction,
    Time,
    Backface,
    Mouse,
    Cpu,
    Expert,
    Signal,
    Station,
    Access,
    Denied,
    Plugin,
    Uncouple,
}

struct Line {
    kind: Kind,
    text: String,
    remaining: f64,
    offset: [f32; 2],
    alpha: f32,
    fresh: bool,
}

#[derive(Default)]
pub(super) struct Messages {
    lines: Vec<Line>,
    last: Option<f64>,
    boarding: Option<usize>,
    deadline: Option<u64>,
}

fn arrival(lang: &Language, name: &str, kind: StationType, record: Option<StopRecord>) -> String {
    let late = record.and_then(|s| s.arrival_delta).unwrap_or(0.);
    let offset = record.map_or(0., |s| s.offset);
    let key = if late > 1. {
        "message.station_arrival_late"
    } else if late < -1. {
        "message.station_arrival_early"
    } else {
        "message.station_arrival"
    };
    let mut text = lang
        .get(key)
        .unwrap_or("You have arrived at [name].")
        .replace("[time]", &clock(late.abs()));
    let delimiter = lang
        .get("message.delimiter")
        .filter(|s| !s.is_empty())
        .unwrap_or(" ");
    if offset.abs() > 0.1 {
        let (id, fallback) = if offset < 0. {
            ("message.station_overrun", "Overrun: [difference] m.")
        } else {
            ("message.station_underrun", "Underrun: [difference] m.")
        };
        text.push_str(delimiter);
        text.push_str(
            &lang
                .get(id)
                .unwrap_or(fallback)
                .replace("[difference]", &format!("{:.1}", offset.abs())),
        );
    }
    if kind == StationType::Terminal {
        text.push_str(delimiter);
        text.push_str(
            lang.get("message.station_terminal")
                .unwrap_or("This is the terminal station."),
        );
    }
    text.replace("[name]", name)
}

impl Messages {
    pub(super) fn reset_station(&mut self) {
        self.boarding = None;
        self.deadline = None;
        self.lines
            .retain(|l| matches!(l.kind, Kind::Missing | Kind::Load));
    }
    pub(super) fn put(&mut self, kind: Kind, text: String, remaining: f64) {
        if let Some(line) = self.lines.iter_mut().find(|l| l.kind == kind) {
            line.text = text;
            line.remaining = remaining;
        } else {
            self.lines.push(Line {
                kind,
                text,
                remaining,
                offset: [0.; 2],
                alpha: 0.,
                fresh: true,
            });
        }
    }
    fn startup(&mut self, missing: usize, errors: usize, warnings: usize) {
        if missing > 0 {
            self.put(Kind::Missing, format!("{missing} file(s) not found"), 10.);
        }
        let summary = match (errors, warnings) {
            (0, 0) => return,
            (0, w) => format!("{w} warning(s)"),
            (e, 0) => format!("{e} error(s)"),
            (e, w) => format!("{e} error(s), {w} warning(s)"),
        };
        self.put(Kind::Load, summary, 10.);
    }
    pub(super) fn tick(&mut self, elapsed: f64, counts: [usize; 3], e: &HudElement) {
        let dt = if let Some(t) = self.last {
            (elapsed - t).max(0.)
        } else {
            let [missing, errors, warnings] = counts;
            self.startup(missing, errors, warnings);
            elapsed
        };
        self.last = Some(elapsed);
        self.advance(e, dt);
    }
    pub(super) fn station(
        &mut self,
        lang: &Language,
        state: StationState,
        name: &str,
        kind: StationType,
        record: Option<StopRecord>,
        now: f64,
    ) {
        if let StationState::Boarding { station, departure } = state
            && now < departure
        {
            if self.boarding != Some(station) {
                self.boarding = Some(station);
                self.deadline = None;
                self.put(
                    Kind::Arrival,
                    arrival(lang, name, kind, record.filter(|r| r.station == station)),
                    if kind == StationType::Normal {
                        f64::INFINITY
                    } else {
                        10.
                    },
                );
            }
            let seconds = (departure - now + 1.).max(0.) as u64;
            if kind == StationType::Normal && self.deadline != Some(seconds) {
                let text = lang
                    .get("message.station_deadline")
                    .unwrap_or("Departure is expected in [time].")
                    .replace("[time]", &clock(seconds as f64));
                self.deadline = Some(seconds);
                self.put(Kind::Countdown, text, f64::INFINITY);
            }
        } else if let Some(i) = self.boarding.take() {
            self.deadline = None;
            for line in &mut self.lines {
                if matches!(line.kind, Kind::Arrival | Kind::Countdown) {
                    line.remaining = 0.;
                }
            }
            if kind == StationType::Normal {
                match state {
                    StationState::Completed(station) if station == i => {
                        self.departure(lang, false, 5.)
                    }
                    StationState::Boarding { station, .. } if station == i => {
                        self.departure(lang, true, 5.)
                    }
                    _ => {}
                }
            }
        }
    }
    pub(super) fn departure(&mut self, lang: &Language, manual: bool, remaining: f64) {
        let (key, fallback) = if manual {
            (
                "message.station_depart_closedoors",
                "Boarding complete. You may close the doors now.",
            )
        } else {
            ("message.station_depart", "Boarding complete.")
        };
        self.put(
            Kind::Depart,
            lang.get(key).unwrap_or(fallback).to_owned(),
            remaining,
        );
    }
    fn advance(&mut self, e: &HudElement, dt: f64) {
        let moving = e.transition & 1 != 0;
        let fading = e.transition & 2 != 0;
        let mut row = 0;
        self.lines.retain_mut(|line| {
            if line.fresh {
                line.fresh = false;
                if moving {
                    line.offset = e.transition_vector;
                }
                line.alpha = if fading && !moving { 0. } else { 1. };
            }
            let live = dt.min(line.remaining);
            line.remaining = (line.remaining - dt).max(0.);
            let keep = line.remaining > 0.;
            if fading {
                line.alpha = ((line.alpha + live as f32).min(1.) - (dt - live) as f32).max(0.);
            }
            let mut target = [0., e.value[1] * row as f32];
            if keep {
                row += 1;
            } else if moving && !fading {
                target = e.transition_vector;
            }
            for (v, to) in line.offset.iter_mut().zip(target) {
                let delta = to - *v;
                let rate = if moving { 2. } else { 12. };
                *v += delta.signum() * delta.abs().min((rate * delta.abs() + 0.1) * dt as f32);
            }
            keep || if fading {
                line.alpha > 0.
            } else {
                moving && line.offset != target
            }
        });
    }
    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        e: &HudElement,
        [w, h]: [i32; 2],
        capture: bool,
        top: i32,
    ) -> i32 {
        let size = match e.text_size {
            0 => 12,
            1 => 14,
            2 => 16,
            _ => 20,
        };
        let mut bottom = 0;
        for (i, line) in self.lines.iter().enumerate() {
            // A one-shot capture has no earlier presentation frames for the entrance animation.
            let (offset, opacity) = if capture && line.remaining > 0. {
                ([0., i as f32 * e.value[1]], 1.)
            } else {
                (line.offset, line.alpha)
            };
            if opacity <= 0. {
                continue;
            }
            let width = ui.width(&line.text, size, false);
            let x = align(e.alignment[0], w - width)
                + (e.position[0] + offset[0] + e.value[0] * i as f32 + e.text_position[0]).round()
                    as i32;
            let y = top
                + align(e.alignment[1], h)
                + (e.position[1] + offset[1] + e.text_position[1]).round() as i32
                - size / 2;
            let [r, g, b, a] = e.text_color;
            let color = match (r, g, b) {
                (0, 0, 0) => match line.kind {
                    Kind::Missing | Kind::Load => 0xff00b3,
                    Kind::Plugin | Kind::Denied => 0xff5555,
                    _ => 0xffffff,
                },
                _ => u32::from_be_bytes([0, r, g, b]),
            };
            let alpha = (opacity * opacity * f32::from(a)) as u8;
            if e.text_shadow {
                ui.faded_text([x + 1, y + 1], &line.text, size, false, 0, alpha);
            }
            ui.faded_text([x, y], &line.text, size, false, color, alpha);
            bottom = bottom.max(y + size + 4);
        }
        bottom
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    #[test]
    fn harbour_countdown_and_completion_follow_the_live_window() -> Result<()> {
        let lang = Language::read(&crate::ui::asset().join("Languages/en-US.xlf"))?;
        let mut messages = Messages::default();
        let record = StopRecord {
            station: 0,
            arrival_delta: None,
            departure_delta: None,
            offset: 0.,
        };
        let stop = StationState::Boarding {
            station: 0,
            departure: 115.,
        };
        messages.startup(4, 0, 1);
        messages.station(
            &lang,
            stop,
            "Harbour",
            StationType::Normal,
            Some(record),
            102.3,
        );
        assert_eq!(
            messages
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            [
                "4 file(s) not found",
                "1 warning(s)",
                "You have arrived at Harbour.",
                "Departure is expected in 00:00:13."
            ]
        );
        messages.station(
            &lang,
            stop,
            "Harbour",
            StationType::Normal,
            Some(record),
            106.9,
        );
        assert_eq!(messages.lines.len(), 4);
        assert_eq!(messages.lines[3].text, "Departure is expected in 00:00:09.");
        messages.station(
            &lang,
            StationState::Completed(0),
            "Harbour",
            StationType::Normal,
            Some(record),
            115.,
        );
        assert_eq!(messages.lines[4].text, "Boarding complete.");
        assert_eq!(messages.lines[4].remaining, 5.);
        messages.station(
            &lang,
            StationState::Completed(0),
            "Harbour",
            StationType::Normal,
            Some(record),
            116.,
        );
        assert_eq!(messages.lines.len(), 5);
        Ok(())
    }
    #[test]
    fn terminal_timing_distance_and_localization() -> Result<()> {
        let record = StopRecord {
            station: 1,
            arrival_delta: Some(-61.5),
            departure_delta: None,
            offset: -0.45,
        };
        for code in ["en-US", "zh-HK", "ja-JP"] {
            let lang = Language::read(&crate::ui::asset().join(format!("Languages/{code}.xlf")))?;
            let message = arrival(&lang, "Terminus", StationType::Terminal, Some(record));
            assert!(
                message.contains("Terminus") && message.contains("00:01:01"),
                "{message}"
            );
            assert!(!message.contains('['));
            if code == "en-US" {
                assert!(
                    message.contains("Overrun:") && message.contains("terminal station."),
                    "{message}"
                );
            }
        }
        Ok(())
    }
    #[test]
    fn timed_rows_fade_and_close_the_gap() -> Result<()> {
        let skin = openbve_formats::interface::parse_hud(
            "[element]\nsubject=messages\ntransition=3\ntransitionvector=0,-40\nvalue=0,20",
        )?;
        let mut m = Messages::default();
        m.startup(2, 1, 3);
        m.put(Kind::Countdown, "Countdown".into(), f64::INFINITY);
        m.advance(&skin[0], 1.);
        assert_eq!(m.lines[2].offset[1], 40.);
        m.advance(&skin[0], 9.);
        m.advance(&skin[0], 0.5);
        assert_eq!(m.lines[0].alpha, 0.5);
        m.advance(&skin[0], 0.5);
        assert_eq!(m.lines.len(), 1);
        assert_eq!(m.lines[0].offset[1], 0.);
        Ok(())
    }
}
