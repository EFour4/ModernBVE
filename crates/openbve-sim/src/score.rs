//! OpenBVE/Game/Score/Score.cs and Score.Values.cs. Accumulate continuous
//! faults in simulation seconds and round only when the fault clears.
use super::{Controls, STEP, StationState, TrackDistance, Train, service::sides};
use openbve_formats::route::{Side, Station, StationType, StopMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScoreKind {
    DoorsOpened,
    Overspeed,
    Toppling,
    Derailed,
    PassedRedSignal,
    ArrivedAtStation,
    PerfectTimeBonus,
    Late,
    PerfectStopBonus,
    Stop,
    PrematureDeparture,
    PassengerDiscomfort,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScoreEvent {
    pub kind: ScoreKind,
    pub points: i32,
    pub time: f64,
    pub position: TrackDistance,
}

#[derive(Debug, Default)]
pub struct SessionScore {
    pub current: i32,
    pub maximum: i32,
    pub events: Vec<ScoreEvent>,
    pub stops: Vec<StopRecord>,
    pub black_box: Vec<BlackBoxEntry>,
    next_sample: f64,
    arrival: usize,
    departure: Option<(usize, f64)>,
    doors: f64,
    speeding: f64,
    toppling: f64,
    red: bool,
    derailed: bool,
    passenger: Passengers,
}

/// Deltas are seconds late. Offset is metres short of the stop marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StopRecord {
    pub station: usize,
    pub arrival_delta: Option<f64>,
    pub departure_delta: Option<f64>,
    pub offset: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlackBoxEntry {
    pub time: f64,
    pub position: TrackDistance,
    pub speed: f32,
    pub acceleration: f32,
    pub driver: Controls,
    pub safety: Controls,
}

// TrainManager/Cargo/Passengers.cs:38–76. A rigid consist gives every
// coach the same acceleration and loading ratio.
#[derive(Debug, Default)]
struct Passengers {
    ratio: f64,
    acceleration: f64,
    difference: f64,
    timer: f64,
}
impl Passengers {
    fn discomfort(&mut self, acceleration: f64) -> bool {
        let delta = acceleration - self.acceleration;
        let change = (0.25 + 0.10 * delta.abs()) * STEP;
        self.acceleration += delta.clamp(-change, change);
        self.difference += (acceleration - self.acceleration) * STEP;
        let change = (0.10 + 0.35 * self.difference.abs()) * STEP;
        self.difference -= self.difference.clamp(-change, change);
        let fallen = self.ratio > 0. && self.difference.abs() > 1. / self.ratio;
        let charge = fallen && self.timer == 0.;
        self.timer = (self.timer - STEP).max(0.);
        if fallen && self.timer == 0. {
            self.timer = 5.;
        }
        charge
    }
}
pub(super) fn player_stop(s: &Station) -> bool {
    matches!(
        s.stop_mode,
        StopMode::AllStop | StopMode::PlayerStop | StopMode::PlayerRequest
    )
}
fn counts(stations: &[Station], index: usize) -> bool {
    index == 0
        || !matches!(
            stations[index - 1].kind,
            StationType::ChangeEnds | StationType::Jump(_)
        )
}
fn accrue(counter: &mut f64, rate: f64, factor: f64) -> i32 {
    if rate > 0. {
        *counter += rate * STEP;
        0
    } else {
        (factor * std::mem::take(counter)).ceil() as i32
    }
}
impl SessionScore {
    pub(super) fn new(stations: &[Station], start: Option<usize>) -> Self {
        // GameWindow.cs:838–854 excludes the initial stop and stations
        // immediately following a change of ends or scripted jump.
        let stops = stations
            .iter()
            .enumerate()
            .filter(|(i, s)| Some(*i) != start && player_stop(s) && counts(stations, *i))
            .count();
        Self {
            maximum: i32::try_from(stops.max(1))
                .unwrap_or(i32::MAX)
                .saturating_mul(100),
            arrival: start.map_or(0, |i| i + 1),
            ..Default::default()
        }
    }
    pub fn rating(&self) -> f64 {
        (f64::from(self.current) / f64::from(self.maximum.max(1))).clamp(0., 1.)
    }
    pub(super) fn jump(&mut self, station: usize) {
        // Host.ProcessJump never awards the destination or pays twice
        // for a previously visited station after jumping backwards.
        self.arrival = self.arrival.max(station + 1);
        self.departure = None;
        self.next_sample = f64::NEG_INFINITY;
        self.doors = 0.;
        self.speeding = 0.;
        self.toppling = 0.;
        self.red = false;
        self.passenger = Passengers::default();
    }
    // OpenBVE/Game/Game.cs UpdateBlackBox plus the immediate samples
    // emitted when the driver moves a handle. Keep both sides of ATS.
    pub(super) fn record(&mut self, train: &Train, time: f64, driver: Controls, safety: Controls) {
        if time >= self.next_sample {
            self.next_sample = time + 1.;
        } else if self
            .black_box
            .last()
            .is_some_and(|entry| entry.driver == driver)
        {
            return;
        }
        let center = train.position() - train.cars.first().map_or(0., |c| c.offset);
        self.black_box.push(BlackBoxEntry {
            time,
            position: TrackDistance(center),
            speed: train.speed() as f32,
            acceleration: train.acceleration() as f32,
            driver,
            safety,
        });
    }
    fn add(&mut self, train: &Train, time: f64, kind: ScoreKind, points: i32) {
        if points != 0 {
            self.current = self.current.saturating_add(points);
            self.events.push(ScoreEvent {
                kind,
                points,
                time,
                position: TrackDistance(train.position()),
            });
        }
    }
    pub(super) fn update(
        &mut self,
        train: &Train,
        stations: &[Station],
        time: f64,
        limit: f64,
        red: bool,
    ) {
        use ScoreKind::*;
        let speed = train.speed().abs();
        let open = train.doors.fraction().map(|v| v != 0.);
        let bad = open != [false; 2]
            && !(speed < 0.1
                && matches!(train.station(),
            StationState::Boarding{station,..} if stations.get(station).is_some_and(|s|sides(s.doors)==open)));
        let doors = accrue(&mut self.doors, if bad { speed + 0.25 } else { 0. }, -10.);
        self.add(train, time, DoorsOpened, doors);
        let overspeed = accrue(&mut self.speeding, speed - 0.277777777777778 - limit, -1.);
        self.add(train, time, Overspeed, overspeed);
        let topples = train.cars().iter().any(|car| car.roll.topples);
        let topple = accrue(&mut self.toppling, f64::from(topples), -10.);
        self.add(train, time, Toppling, topple);
        if !self.derailed && train.cars().iter().any(|car| car.roll.derailed) {
            self.add(
                train,
                time,
                Derailed,
                (-1000_i32).saturating_sub(self.current.max(0)),
            );
            self.derailed = true;
        }
        if red && !self.red {
            self.add(train, time, PassedRedSignal, -100);
        }
        self.red = red;
        if let StationState::Boarding { station, departure } = train.station()
            && let Some(s) = stations.get(station)
        {
            self.passenger.ratio = s.passenger_ratio;
            if self.departure.is_none_or(|(i, _)| i != station) {
                self.stops.push(StopRecord {
                    station,
                    arrival_delta: s.arrival.map(|scheduled| time - scheduled),
                    departure_delta: None,
                    offset: train
                        .station_stop(s)
                        .map_or(0., |stop| stop.position.0 - train.position()),
                });
            }
            self.departure = Some((station, departure));
            if station >= self.arrival {
                if counts(stations, station) {
                    self.arrive(train, s, time);
                }
                self.arrival = station + 1;
            }
        }
        if let Some((i, departure)) = self.departure
            && let Some(station) = stations.get(i)
        {
            let leaving = if station.doors == Side::None {
                speed > 1.5
            } else {
                train.station() == StationState::Completed(i)
            };
            if leaving {
                if let Some(stop) = self.stops.last_mut() {
                    stop.departure_delta = station.departure.map(|scheduled| time - scheduled);
                }
                if departure.is_finite() && time < departure {
                    self.add(
                        train,
                        time,
                        PrematureDeparture,
                        (-1.5 * (departure - time)).ceil() as i32,
                    );
                }
                self.departure = None;
            }
        }
        if self.passenger.discomfort(train.acceleration()) {
            self.add(train, time, PassengerDiscomfort, -20);
        }
    }
    fn arrive(&mut self, train: &Train, s: &Station, time: f64) {
        use ScoreKind::*;
        self.add(train, time, ArrivedAtStation, 100);
        if let Some(arrival) = s.arrival {
            let d = time - arrival;
            if (-5.0..=0.).contains(&d) {
                self.add(train, time, PerfectTimeBonus, 15);
            } else if d > 0. {
                self.add(
                    train,
                    time,
                    Late,
                    (-0.333333333333333 * (d - 1.)).ceil() as i32,
                );
            }
        }
        if let Some(stop) = train.station_stop(s) {
            let d = stop.position.0 - train.position();
            let t = if d >= 0. { stop.backward } else { stop.forward };
            let r = ((d * d + 1.).sqrt() - 1.) / ((t * t + 1.).sqrt() - 1.);
            if r < 0.01 {
                self.add(train, time, PerfectStopBonus, 15);
            } else {
                let error = (r.min(1.) - 0.01) * 1.01010101010101;
                self.add(train, time, Stop, (-50. * error).ceil() as i32);
            }
        }
    }
}
