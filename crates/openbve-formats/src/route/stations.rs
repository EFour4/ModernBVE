//! Namespaces/Track/Track.cs Sta, Station, RailStop and StopPos.
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopMode {
    AllStop,
    AllPass,
    PlayerPass,
    PlayerStop,
    PlayerRequest,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StationType {
    Normal,
    Terminal,
    ChangeEnds,
    Jump(i32),
    Request,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafetySystem {
    Ats,
    Atc,
    Any,
}
#[derive(Debug)]
pub struct Stop {
    pub rail: RailId,
    pub position: TrackDistance,
    pub direction: i32,
    pub backward: f64,
    pub forward: f64,
    pub cars: i32,
}
#[derive(Debug)]
pub struct Station {
    pub name: String,
    pub position: TrackDistance,
    pub arrival: Option<f64>,
    pub departure: Option<f64>,
    pub kind: StationType,
    pub stop_mode: StopMode,
    pub dummy: bool,
    pub pass_alarm: bool,
    pub doors: Side,
    pub force_stop: bool,
    pub system: SafetySystem,
    pub arrival_radius: f64,
    pub departure_radius: f64,
    pub arrival_sound: String,
    pub departure_sound: String,
    pub dwell: f64,
    pub passenger_ratio: f64,
    pub timetable: Option<i32>,
    pub reopen: f64,
    pub reopen_limit: i32,
    pub interference: f64,
    pub max_interference: i32,
    pub stops: Vec<Stop>,
    pub request: Option<RequestStop>,
}
#[derive(Debug)]
pub struct RequestStop {
    pub position: TrackDistance,
    pub early: Option<f64>,
    pub late: Option<f64>,
    pub probabilities: [i32; 3],
    pub max_cars: i32,
    pub full_speed: bool,
    pub stop_messages: [String; 3],
    pub pass_messages: [String; 3],
}
impl Station {
    pub(super) fn parse(
        c: &Command,
        legacy: bool,
        previous: Option<i32>,
        rng: &mut ScriptRandom,
    ) -> Self {
        let a = c.arg(1).to_ascii_uppercase();
        let d = c.arg(2).to_ascii_uppercase();
        let (stop_mode, arrival) = match a.split(':').next().unwrap_or("") {
            "B" => (StopMode::PlayerPass, a.get(2..).and_then(time)),
            "S" => (StopMode::PlayerStop, a.get(2..).and_then(time)),
            "P" | "L" => (StopMode::AllPass, None),
            _ => (StopMode::AllStop, time(&a)),
        };
        let (kind, departure) = match d.split(':').next().unwrap_or("") {
            "T" | "=" => (StationType::Terminal, d.get(2..).and_then(time)),
            "C" => (StationType::ChangeEnds, d.get(2..).and_then(time)),
            "J" if !legacy => {
                let mut values = d.split(':').skip(1);
                (
                    values
                        .next()
                        .and_then(|v| v.parse().ok())
                        .map_or(StationType::Normal, StationType::Jump),
                    values.next().and_then(time),
                )
            }
            _ => (StationType::Normal, time(&d)),
        };
        let system = match c
            .arg(if legacy { 4 } else { 6 })
            .to_ascii_uppercase()
            .as_str()
        {
            "ATC" | "1" => SafetySystem::Atc,
            "ATS" | "0" => SafetySystem::Ats,
            "" if legacy => SafetySystem::Atc,
            "" => SafetySystem::Ats,
            _ => SafetySystem::Any,
        };
        let doors = if legacy {
            Side::Both
        } else {
            Side::parse(c.arg(4), false)
        };
        let force_stop = c.int(if legacy { 3 } else { 5 }, 0) == 1;
        let dwell = c.num(8, 15.);
        let jam = c.num(9, 100.);
        let tt = c.int(11, -1);
        let (interference, max_interference) = if legacy {
            (0., 10)
        } else {
            let interference = c.num(14, rng.draw(0., 30., false)).max(0.);
            let mut rate = c.int(15, rng.draw(1., 99., true) as i32);
            if !(1..100).contains(&rate) {
                rate = rng.draw(1., 99., true) as i32;
            }
            (interference, rate)
        };
        Self {
            name: c.arg(0).into(),
            position: TrackDistance(c.position),
            arrival,
            departure,
            kind,
            stop_mode,
            dummy: a == "D" || c.arg(0).is_empty() && doors == Side::None && force_stop,
            pass_alarm: !legacy && c.int(3, 0) == 1,
            doors,
            force_stop,
            system,
            arrival_radius: 30.,
            departure_radius: 30.,
            arrival_sound: if legacy {
                String::new()
            } else {
                c.arg(7).into()
            },
            departure_sound: c.arg(if legacy { 5 } else { 10 }).into(),
            dwell: if legacy {
                15.
            } else if dwell < 0. {
                dwell
            } else {
                dwell.max(5.)
            },
            passenger_ratio: if legacy || jam < 0. { 1. } else { jam * 0.01 },
            timetable: if legacy {
                None
            } else if tt == -1 {
                previous
            } else {
                Some(tt)
            },
            reopen: c.num(12, 0.).max(0.) * 0.01,
            reopen_limit: c.int(13, if legacy { 0 } else { 5 }).max(0),
            interference,
            max_interference,
            stops: Vec::new(),
            request: None,
        }
    }
    pub(super) fn stop(&mut self, c: &Command, s: &Settings, secondary: bool) {
        let i = usize::from(secondary);
        let tol = |k| {
            let x = c.length(k, &s.units, 5.);
            if x <= 0. { 5. } else { x }
        };
        self.stops.push(Stop {
            rail: RailId(if secondary { c.int(0, 0) } else { 0 }),
            position: TrackDistance(c.position),
            direction: c.int(i, 0),
            backward: tol(i + 1),
            forward: tol(i + 2),
            cars: c.int(i + 3, 0),
        });
    }
}
impl Route {
    pub(super) fn stations_finish(&mut self) {
        let reverse = self.settings.config.direction == TrackDirection::Reverse;
        let interval = self.settings.config.interval.0;
        let defaults = self.points.is_empty();
        let last = self.stations.len().saturating_sub(1);
        // Change-ends and jump destinations must accept all trains.
        for i in 1..self.stations.len() {
            let target = match self.stations[i].kind {
                StationType::ChangeEnds => i + 1,
                StationType::Jump(index) => index as usize,
                _ => continue,
            };
            if let Some(next) = self.stations.get_mut(target) {
                next.stop_mode = StopMode::AllStop;
            } else {
                self.stations[i].kind = StationType::Terminal;
            }
        }
        for (i, s) in self.stations.iter_mut().enumerate() {
            if let (Some(a), Some(b)) = (s.stops.first(), s.stops.last()) {
                if defaults {
                    let x = match s.doors {
                        Side::Left => -2.5,
                        Side::Right => 2.5,
                        _ => 0.,
                    };
                    self.points.push(Point {
                        position: a.position,
                        rail: RailId(0),
                        text: s.name.clone(),
                        pose: Pose {
                            offset: DVec2::new(x, 2.8),
                            ..Pose::default()
                        },
                    });
                }
                self.events.push(PlacedEvent::new(
                    b.position.0 + b.forward + interval,
                    if reverse {
                        Event::StationStart(i)
                    } else {
                        Event::StationEnd(i)
                    },
                ));
            } else {
                s.stop_mode = StopMode::AllPass;
            }
            if i == 0
                && matches!(
                    s.kind,
                    StationType::ChangeEnds | StationType::Jump(_) | StationType::Terminal
                )
            {
                s.kind = StationType::Normal;
            }
            if reverse && i == 0 || !reverse && i == last {
                s.kind = StationType::Terminal;
            }
            if reverse && i == last && s.kind == StationType::Terminal {
                s.kind = StationType::Normal;
            }
        }
    }
}
