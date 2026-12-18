//! Station stop markers, dwell and side-specific door interlocks.
use super::*;
use openbve_formats::route::{RailId, Side, Station, StationType, Stop, StopMode};
use openbve_formats::train::DoorMode;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StationState {
    Approaching,
    Boarding { station: usize, departure: f64 },
    Completed(usize),
    Missed(usize),
}

#[derive(Clone, Debug)]
pub struct Doors {
    fraction: [f64; 2],
    target: [bool; 2],
    pub buttons: [bool; 2],
    pub unlocked: Side,
    pub open_seconds: f64,
    pub close_seconds: f64,
}
impl Default for Doors {
    fn default() -> Self {
        // CarBase.DetermineDoorClosingSpeed, no sound buffers loaded.
        Self {
            fraction: [0.; 2],
            target: [false; 2],
            buttons: [false; 2],
            unlocked: Side::Both,
            open_seconds: 1. / 0.8,
            close_seconds: 1. / 0.8,
        }
    }
}
pub(super) fn sides(side: Side) -> [bool; 2] {
    [
        matches!(side, Side::Left | Side::Both),
        matches!(side, Side::Right | Side::Both),
    ]
}
impl Doors {
    /// TrainManager/Train/Doors.cs, AnticipatedOpen can lead the moving leaf.
    pub fn target(&self) -> [bool; 2] {
        self.target
    }

    pub fn fraction(&self) -> [f64; 2] {
        self.fraction
    }
    pub fn secured(&self) -> bool {
        self.target == [false; 2] && self.fraction == [0.; 2]
    }
    fn set(&mut self, side: Side, open: bool) {
        for (i, command) in sides(side).into_iter().enumerate() {
            if command && sides(self.unlocked)[i] {
                self.target[i] = open;
            }
        }
    }
    pub fn close(&mut self, side: Side) {
        self.set(side, false);
    }
    pub(super) fn tick(&mut self) {
        for (x, open) in self.fraction.iter_mut().zip(self.target) {
            *x = if open {
                (*x + STEP / self.open_seconds.max(STEP)).min(1.)
            } else {
                (*x - STEP / self.close_seconds.max(STEP)).max(0.)
            };
        }
    }
}

// RouteStation.GetStopIndex scans backwards. Its all-cars slot holds the
// current longer-train candidate, with the final marker as the fallback.
fn marker(station: &Station, cars: usize, rail: RailId) -> Option<&Stop> {
    let mut longer: Option<&Stop> = None;
    let mut all = None;
    for stop in station.stops.iter().rev().filter(|s| s.rail == rail) {
        if stop.cars == cars as i32 {
            return Some(stop);
        }
        if stop.cars == 0 {
            all = longer;
        }
        if stop.cars > cars as i32 && longer.is_none_or(|s| s.cars >= stop.cars) {
            longer = Some(stop);
        }
    }
    all.or(longer)
        .or_else(|| station.stops.last().filter(|s| s.rail == rail))
}

impl Train {
    pub fn front_rail(&self) -> RailId {
        // TrainBase.TrainMovement.FrontCarTrackIndex uses route direction,
        // not the current sign of velocity or reverser handle.
        if self.reverse_route {
            self.cars.last().map_or(RailId(0), |c| c.followers[1].rail)
        } else {
            self.cars.first().map_or(RailId(0), |c| c.followers[0].rail)
        }
    }
    pub fn station_stop<'a>(&self, station: &'a Station) -> Option<&'a Stop> {
        marker(station, self.cars.len(), self.front_rail())
    }
    pub(super) fn jump_to(&mut self, station: usize, target: &Station, position: TrackDistance) {
        self.reposition(station, position, sides(target.doors));
    }
    pub(super) fn reposition(&mut self, station: usize, position: TrackDistance, doors: [bool; 2]) {
        self.front = position;
        self.speed = 0.;
        self.acceleration = 0.;
        self.driver_body.reset();
        self.constant_speed = false;
        self.power = Default::default();
        self.doors.unlocked = Side::Both;
        self.doors.target = doors;
        self.doors.buttons = [false; 2];
        self.station = StationState::Approaching;
        self.next_station = station;
        for car in &mut self.cars {
            car.jump(position.0, self.doors.fraction());
        }
        self.sync_ends();
    }
    pub fn open_doors(&mut self, side: Side) {
        if self.speed.abs() < 0.1 / 3.6 {
            self.doors.set(side, true);
        }
    }
    pub(super) fn next_stop<'a>(
        &self,
        stations: &'a [Station],
        ai: bool,
    ) -> Option<(usize, &'a Station, &'a Stop)> {
        stations
            .iter()
            .enumerate()
            .skip(self.next_station)
            .find_map(|(i, s)| {
                let call = match s.stop_mode {
                    StopMode::AllStop => true,
                    StopMode::PlayerPass => ai,
                    StopMode::AllPass => false,
                    StopMode::PlayerStop | StopMode::PlayerRequest => !ai,
                };
                if !call || s.dummy {
                    return None;
                }
                Some((i, s, self.station_stop(s)?))
            })
    }
    pub(super) fn service(&mut self, stations: &[Station], time: f64, ai: bool) {
        let Some((i, s, stop)) = self.next_stop(stations, ai) else {
            return;
        };
        if let StationState::Boarding { departure, .. } = self.station {
            // TrainManager/Train/Station.cs:445-471. Only fully open doors at
            // scheduled stops impart a sideways impulse from boarding passengers.
            if s.doors != Side::None
                && self.doors.fraction != [0.; 2]
                && let Some(random) = &mut self.loading_sway
            {
                let probability = 2. * s.passenger_ratio * STEP;
                for car in &mut self.cars {
                    if car.spec.loading_sway && probability >= random.next_double() {
                        let side = usize::from(random.next_double() >= 0.5);
                        if self.doors.fraction[side] == 1. {
                            car.roll.impulse += if side == 0 { -1. } else { 1. };
                        }
                    }
                }
            }
            if time >= departure - self.doors.close_seconds
                && (ai || self.dat.devices.close != DoorMode::Manual)
            {
                self.doors.close(Side::Both);
            }
            if self.doors.secured()
                && (time >= departure
                    || (s.kind == StationType::Normal
                        && s.doors != Side::None
                        && self.dat.devices.close == DoorMode::Manual
                        && !ai))
            {
                self.station = StationState::Completed(i);
                self.next_station = i + 1;
            }
            return;
        }
        let remaining = stop.position.0 - self.position();
        if remaining < -stop.forward {
            self.station = StationState::Missed(i);
            self.next_station = i + 1;
        } else if remaining < stop.backward && remaining > -stop.forward {
            if self.acceleration.abs() < 0.1 / 3.6
                && (ai || self.dat.devices.open != DoorMode::Manual)
            {
                self.open_doors(s.doors);
            }
            if self.speed.abs() < 1. / 3.6
                && sides(s.doors)
                    .iter()
                    .enumerate()
                    .all(|(j, required)| !*required || self.doors.target[j])
            {
                self.boarding_departure = s.departure.unwrap_or(0.).max(time + s.dwell);
                let departure = if s.kind == StationType::Terminal {
                    f64::INFINITY
                } else {
                    self.boarding_departure
                };
                self.station = StationState::Boarding {
                    station: i,
                    departure,
                };
            }
        }
    }
}
