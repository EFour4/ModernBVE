//! Timetable simulation. Each driver observes the same occupancy
//! snapshot per tick. Route section IDs start at one (zero is the initial block).
use super::*;
mod intervals;
mod switches;
pub(crate) use switches::Follower;
pub use switches::TrackSwitch;
mod uncouple;
use openbve_formats::route::{Event, RailId, Route, Settings, StationType};
use std::time::Duration;
pub use uncouple::{CouplerEnd, UncoupleError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrainId(pub usize);
#[derive(Clone, Copy, Debug)]
pub enum Driver {
    Manual(Controls),
    Automatic,
}
#[derive(Clone, Copy, Debug)]
pub struct Signal {
    pub aspect: i32,
    pub block_aspect: i32,
    pub limit: f64,
    pub occupied: bool,
    pub permission: bool,
    sole_occupant: Option<TrainId>,
    clear_aspect: i32,
}
impl Signal {
    /// Section.GetPluginSignal excludes the receiving train from occupancy.
    pub fn aspect_for(&self, id: TrainId) -> i32 {
        if self.sole_occupant == Some(id) {
            self.clear_aspect
        } else {
            self.aspect
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Beacon {
    pub train: TrainId,
    pub position: TrackDistance,
    pub kind: i32,
    pub data: i32,
    pub section: i32,
    pub aspect: Option<i32>,
    pub distance: Option<f64>,
}

struct Traffic {
    detached_from: Option<TrainId>,
    train: Train,
    destination: i32,
    driver: Driver,
    score: SessionScore,
    receiver: f64,
    sync_elapsed: f64,
}

fn receiver_position(train: &Train) -> f64 {
    train
        .cars
        .first()
        .map_or(train.position(), |c| c.center + c.spec.beacon_receiver)
}

pub struct World<'a> {
    route: &'a Route,
    track_end: Option<f64>,
    requests: Vec<(f64, usize)>,
    player_jump: Option<Controls>,
    switches: Vec<TrackSwitch>,
    signals: Vec<Signal>,
    traffic: Vec<Traffic>,
    schedule: traffic::Timetable,
    intervals: Vec<intervals::Service>,
    pub collisions: bool,
    contacts: u64,
    controls: Vec<(Controls, Controls)>,
    ticks: u64,
    remainder: u128,
    start_time: f64,
    beacons: Vec<Beacon>,
    destinations: Vec<Destination>,
    limits: Vec<(f64, RailId, f64)>,
    /// Equivalent gradient coefficient in metres. Zero preserves BVE resistance.
    pub curve_coefficient: f64,
    /// Half-open distance ranges with a local aerodynamic drag multiplier.
    pub tunnels: Vec<(std::ops::Range<TrackDistance>, f64)>,
}

impl<'a> World<'a> {
    pub fn new(route: &'a Route) -> Self {
        let mut w = Self {
            route,
            player_jump: None,
            requests: route
                .events
                .iter()
                .filter_map(|e| match e.kind {
                    Event::RequestStop(index) => Some((e.position.0, index)),
                    _ => None,
                })
                .collect(),
            track_end: route
                .events
                .iter()
                .find(|e| matches!(e.kind, Event::TrackEnd))
                .map(|e| e.position.0),
            switches: TrackSwitch::collect(route),
            signals: vec![
                Signal {
                    aspect: 0,
                    block_aspect: 0,
                    limit: 0.,
                    occupied: false,
                    permission: false,
                    sole_occupant: None,
                    clear_aspect: 0,
                };
                route.sections.len()
            ],
            traffic: Vec::new(),
            schedule: traffic::Timetable::new(route),
            intervals: Vec::new(),
            collisions: false,
            contacts: 0,
            controls: Vec::new(),
            ticks: 0,
            remainder: 0,
            start_time: route.settings.start_time.unwrap_or(0.),
            beacons: Vec::new(),
            destinations: route
                .events
                .iter()
                .filter_map(|e| {
                    let Event::Destination {
                        kind,
                        next,
                        previous,
                        once,
                        ..
                    } = e.kind
                    else {
                        return None;
                    };
                    Some(Destination {
                        position: e.position.0,
                        kind,
                        next,
                        previous,
                        once,
                        consumed: false,
                    })
                })
                .collect(),
            limits: route
                .events
                .iter()
                .filter_map(|e| match e.kind {
                    Event::Limit { rail, speed, .. } => Some((e.position.0, rail, speed)),
                    _ => None,
                })
                .collect(),
            curve_coefficient: 0.,
            tunnels: Vec::new(),
        };
        w.refresh();
        w
    }
    pub fn add(&mut self, mut train: Train, driver: Driver) -> TrainId {
        switches::initialize(&mut train, self.route, &self.switches);
        let id = TrainId(self.traffic.len());
        let first = self.route.stations.iter().position(score::player_stop);
        let score = SessionScore::new(&self.route.stations, first);
        let receiver = receiver_position(&train);
        let mut destination = self.route.settings.destination;
        update_destination(
            &mut self.destinations,
            id,
            f64::NEG_INFINITY,
            receiver,
            &mut destination,
        );
        if id.0 == 0 {
            self.intervals =
                intervals::Service::spawn(self.route, &train, self.time(), &self.switches);
        }
        self.traffic.push(Traffic {
            detached_from: None,
            receiver,
            destination,
            sync_elapsed: 0.,
            train,
            driver,
            score,
        });
        self.refresh();
        id
    }
    pub fn set_driver(&mut self, id: TrainId, driver: Driver) {
        if let Some(t) = self.traffic.get_mut(id.0) {
            t.driver = driver;
        }
    }
    pub fn train(&self, id: TrainId) -> Option<&Train> {
        self.traffic.get(id.0).map(|t| &t.train)
    }
    pub fn destination(&self, id: TrainId) -> Option<i32> {
        self.traffic.get(id.0).map(|t| t.destination)
    }
    pub fn train_mut(&mut self, id: TrainId) -> Option<&mut Train> {
        self.traffic.get_mut(id.0).map(|t| &mut t.train)
    }
    pub fn score(&self, id: TrainId) -> Option<&SessionScore> {
        self.traffic.get(id.0).map(|t| &t.score)
    }
    /// Begin a new run at a primary-track station. The requested station
    /// counts as the initial stop and awards no arrival points.
    pub fn initialize_station(
        &mut self,
        id: TrainId,
        station: usize,
    ) -> Result<Controls, SimError> {
        let controls = self.jump(id, station)?;
        let traffic = self.traffic.get_mut(id.0).ok_or(SimError::InvalidTrain)?;
        traffic.score = SessionScore::new(&self.route.stations, Some(station));
        if let Some(time) = self.route.settings.start_time {
            self.start_time = time - self.ticks as f64 * STEP;
        }
        self.refresh();
        Ok(controls)
    }
    /// TrainBase.TrainMovement.cs:95–232. The host issues Initialize
    /// before forwarding the crossed beacon callbacks in travel order.
    pub fn jump(&mut self, id: TrainId, station: usize) -> Result<Controls, SimError> {
        self.relocate(id, Some(station), TrackDistance(0.))
    }
    /// Debug seek retains simulation time and uses the normal jump path for
    /// axles, switch occupancy, beacons, train controls and destination.
    pub fn seek(&mut self, id: TrainId, position: TrackDistance) -> Result<Controls, SimError> {
        if !position.0.is_finite() || position.0.abs() > 1_000_000. {
            return Err(SimError::InvalidTrain);
        }
        self.relocate(id, None, position)
    }
    fn relocate(
        &mut self,
        id: TrainId,
        requested: Option<usize>,
        position: TrackDistance,
    ) -> Result<Controls, SimError> {
        let t = self.traffic.get_mut(id.0).ok_or(SimError::InvalidTrain)?;
        let station = requested.unwrap_or_else(|| {
            self.route
                .stations
                .iter()
                .position(|s| {
                    t.train
                        .station_stop(s)
                        .is_some_and(|stop| stop.position.0 >= position.0)
                })
                .unwrap_or(self.route.stations.len())
        });
        let target = if requested.is_some() {
            let target = self
                .route
                .stations
                .get(station)
                .ok_or(SimError::InvalidStation(station))?;
            let stop = t
                .train
                .station_stop(target)
                .filter(|s| s.position.0.is_finite())
                .ok_or(SimError::InvalidStation(station))?;
            Some((target, stop.position))
        } else {
            None
        };
        let from = t.receiver;
        let mut controls = match t.driver {
            Driver::Manual(c) => c,
            Driver::Automatic => Controls::default(),
        };
        controls.power = 0;
        controls.hold = false;
        if !controls.emergency {
            controls.brake =
                if t.train.dat.brake.system == openbve_formats::train::BrakeSystem::AutomaticAir {
                    2
                } else {
                    t.train.dat.handles.brake
                };
        }
        if matches!(t.driver, Driver::Manual(_)) {
            t.driver = Driver::Manual(controls);
        }
        if let Some((target, stop)) = target {
            t.train.jump_to(station, target, stop);
        } else {
            t.train.reposition(station, position, [false; 2]);
        }
        switches::initialize(&mut t.train, self.route, &self.switches);
        t.receiver = receiver_position(&t.train);
        update_axles(
            &mut t.train,
            self.route,
            &mut self.switches,
            self.curve_coefficient,
            &self.tunnels,
        )?;
        t.score.jump(station);
        if let Some((target, _)) = target
            && let Some(time) = target
                .arrival
                .or_else(|| target.departure.map(|d| d - target.dwell))
        {
            // A scripted departure may still occupy the same platform at
            // the authored arrival (e.g. a moving-block following route).
            // Seek within this stop's scheduled dwell only, without changing
            // any service's start time or advancing live physics.
            let arrival = if id.0 == 0 {
                self.schedule.clear_arrival(
                    self.route,
                    &t.train,
                    time,
                    target.departure.unwrap_or(time),
                )
            } else {
                time
            };
            self.start_time = arrival - self.ticks as f64 * STEP;
        }
        self.schedule.relocate();
        let receiver = t.receiver;
        let front = t.train.position();
        self.remainder = 0;
        // Detection uses an open old endpoint, so travelling backward
        // automatically rearms events for a subsequent forward crossing.
        self.beacons.retain(|b| b.train != id);
        update_destination(
            &mut self.destinations,
            id,
            from,
            t.receiver,
            &mut t.destination,
        );
        if id.0 == 0 && !self.intervals.is_empty() {
            self.intervals = intervals::Service::spawn(
                self.route,
                &self.traffic[0].train,
                self.time(),
                &self.switches,
            );
        }
        self.refresh();
        detect(
            self.route,
            &self.signals,
            id,
            from,
            receiver,
            front,
            &mut self.beacons,
        );
        Ok(controls)
    }
    pub fn scripted(&self) -> &[Option<traffic::TrafficState>] {
        &self.schedule.states
    }
    pub fn interval_trains(&self) -> impl Iterator<Item = (&Train, Controls)> {
        self.intervals
            .iter()
            .filter(|s| s.active)
            .map(|s| (&s.train, s.controls))
    }
    pub fn contacts(&self) -> u64 {
        self.contacts
    }
    pub fn preceding(&self, id: TrainId) -> Option<traffic::Vehicle> {
        let t = self.train(id)?;
        self.traffic
            .iter()
            .enumerate()
            .filter(|(n, _)| *n != id.0)
            .map(|(_, v)| traffic::Vehicle::train(&v.train))
            .chain(self.schedule.vehicles.iter().copied())
            .chain(
                self.interval_trains()
                    .map(|(t, _)| traffic::Vehicle::train(t)),
            )
            .filter(|v| {
                v.front > t.position() && v.rail == t.projected_rail(&self.switches, v.rear)
            })
            .min_by(|a, b| a.rear.total_cmp(&b.rear))
    }

    fn resolve_contacts(&mut self) {
        for i in 0..self.traffic.len() {
            let Some(v) = self.preceding(TrainId(i)) else {
                continue;
            };
            let t = &mut self.traffic[i];
            let overlap = t.train.position() - v.rear;
            if overlap <= 0. || t.train.speed() <= v.speed_mps {
                continue;
            }
            self.contacts += 1;
            for car in &mut t.train.cars {
                car.center -= overlap;
                car.speed = v.speed_mps;
                car.perceived_speed = v.speed_mps;
            }
            t.train.speed = v.speed_mps;
            t.train.sync_ends();
            t.receiver = receiver_position(&t.train);
        }
    }
    /// Apply the managed controller's per-tick section choices after
    /// refresh. Occupancy and the next fixed-block snapshot stay independent.
    pub fn apply_wayside(&mut self, updates: &[(usize, i32)]) {
        for &(index, aspect) in updates {
            if let Some(section) = self.route.sections.get(index)
                && section.aspects.contains(&aspect)
                && let Some(signal) = self.signals.get_mut(index)
            {
                signal.aspect = aspect;
                signal.limit = self
                    .route
                    .settings
                    .signal_speeds
                    .get(&aspect)
                    .copied()
                    .unwrap_or(f64::INFINITY);
            }
        }
    }
    pub fn signals(&self) -> &[Signal] {
        &self.signals
    }
    /// CsvRwRouteParser.cs creates an extra two-aspect (0, 4) section
    /// before the first explicit block. Its free aspect is always 4.
    pub fn initial_signal_aspect(&self) -> i32 {
        let end = self
            .route
            .sections
            .first()
            .map_or(f64::INFINITY, |s| s.position.0);
        if self
            .schedule
            .vehicles
            .iter()
            .any(|v| v.rail == RailId(0) && v.rear < end)
            || self
                .interval_trains()
                .any(|(t, _)| t.position() - t.length() < end)
            || self
                .traffic
                .iter()
                .any(|t| t.train.position() - t.train.length() < end)
        {
            0
        } else {
            4
        }
    }
    pub fn grant_permission(&mut self, section: usize) {
        if let Some(i) = section.checked_sub(1)
            && let Some(s) = self.signals.get_mut(i)
        {
            s.permission = true;
            self.refresh();
        }
    }
    /// Consume a scheduled relocation once, for the player plugin and camera.
    pub fn take_player_jump(&mut self) -> Option<Controls> {
        self.player_jump.take()
    }
    pub fn track_end(&self) -> Option<f64> {
        self.track_end
    }
    pub fn ticks(&self) -> u64 {
        self.ticks
    }
    pub fn time(&self) -> f64 {
        self.start_time + self.ticks as f64 * STEP
    }
    pub fn drain_beacons(&mut self) -> impl Iterator<Item = Beacon> + '_ {
        self.beacons.drain(..)
    }
    pub fn render(&self, id: TrainId, index: CarIndex) -> Option<RenderState> {
        self.train(id)?.render(index, self.remainder as f64 / 1e9)
    }
    /// Nanosecond accumulation avoids frame-rate-dependent rounding or dropped ticks.
    pub fn advance(&mut self, elapsed: Duration) -> Result<(), SimError> {
        self.remainder += elapsed.as_nanos() * u128::from(HZ);
        while self.remainder >= 1_000_000_000 {
            self.tick()?;
            self.remainder -= 1_000_000_000;
        }
        Ok(())
    }
    pub fn tick(&mut self) -> Result<(), SimError> {
        self.tick_with(|_, _, _, driver| driver)
    }

    /// Filter driver requests through an external safety system before physics.
    /// Each driver and filter sees the same pre-tick occupancy snapshot.
    pub fn tick_with(
        &mut self,
        mut filter: impl FnMut(TrainId, &Train, &[Signal], Controls) -> Controls,
    ) -> Result<(), SimError> {
        let time = self.time();
        let mut scheduled = Vec::new();
        self.controls.clear();
        self.controls
            .extend(self.traffic.iter().enumerate().map(|(i, t)| {
                if t.detached_from.is_some()
                    && let Driver::Manual(c) = t.driver
                {
                    return (c, c);
                }
                let driver = match t.driver {
                    Driver::Manual(c) => c,
                    Driver::Automatic => t.train.drive(
                        TrainId(i),
                        self.route,
                        &self.signals,
                        &self.traffic,
                        &self.switches,
                    ),
                };
                (driver, filter(TrainId(i), &t.train, &self.signals, driver))
            }));
        for t in &mut self.traffic {
            update_axles(
                &mut t.train,
                self.route,
                &mut self.switches,
                self.curve_coefficient,
                &self.tunnels,
            )?;
        }
        for (i, (t, &(driver, controls))) in self.traffic.iter_mut().zip(&self.controls).enumerate()
        {
            let train = &mut t.train;
            if t.detached_from.is_some() {
                // StaticCars move under their own inertia and brakes, with
                // no active station controller, driver, ATS or scoring.
                train.move_cars();
                train.integrate(controls, time);
                continue;
            }
            if !self.requests.is_empty()
                && let Some(car) = train.cars.first()
            {
                let from = car.center + car.spec.body.axles[1];
                let to = from + car.speed * STEP;
                for &(position, index) in &self.requests {
                    if from < position
                        && to >= position
                        && let Some(station) = self.route.stations.get(index)
                    {
                        train.request_stop(index, station, time, i == 0);
                    }
                }
            }
            // TrackEnd.cs:32-41. Test the actual axles, not body overhang.
            if i == 0
                && let Some(end) = self.track_end
            {
                for car in &mut train.cars {
                    if !car.enable_derailments || car.roll.derailed {
                        continue;
                    }
                    for offset in car.spec.body.axles {
                        let from = car.center + offset;
                        let to = from + car.speed * STEP;
                        if (from < end && to >= end || from > end && to <= end)
                            && !self.switches.iter().any(|s| {
                                s.position <= end
                                    && s.position > end - self.route.settings.config.interval.0
                            })
                        {
                            car.roll.derailed = true;
                            break;
                        }
                    }
                }
            }
            // CarBase.Move advances the independent receiver by the lead
            // car's travel. UpdateTrackFollowers shifts axles only.
            let from = t.receiver;
            t.receiver += train.cars.first().map_or(0., |c| c.speed * STEP);
            train.move_cars();
            update_destination(
                &mut self.destinations,
                TrainId(i),
                from,
                t.receiver,
                &mut t.destination,
            );
            detect(
                self.route,
                &self.signals,
                TrainId(i),
                from,
                t.receiver,
                train.position(),
                &mut self.beacons,
            );
            let previous_station = train.station();
            train.service(
                &self.route.stations,
                time,
                matches!(t.driver, Driver::Automatic),
            );
            if let StationState::Boarding { station, .. } = previous_station
                && train.station() == StationState::Completed(station)
            {
                let target = match self.route.stations[station].kind {
                    StationType::ChangeEnds => Some(station + 1),
                    StationType::Jump(index) => usize::try_from(index).ok(),
                    _ => None,
                };
                if let Some(target) = target.filter(|&j| {
                    self.route
                        .stations
                        .get(j)
                        .is_some_and(|s| train.station_stop(s).is_some())
                }) {
                    scheduled.push((TrainId(i), target));
                }
            }
            let controls = train.monitor(driver, controls, matches!(t.driver, Driver::Automatic));
            train.integrate(controls, time);
            // TrainBase.Physics.cs and CarBase.Synchronize periodically
            // realign the receiver with the axle-derived car centre.
            t.sync_elapsed += STEP;
            if t.sync_elapsed > 10. {
                t.sync_elapsed -= 10.;
                let previous = t.receiver;
                t.receiver = receiver_position(train);
                update_destination(
                    &mut self.destinations,
                    TrainId(i),
                    previous,
                    t.receiver,
                    &mut t.destination,
                );
                detect(
                    self.route,
                    &self.signals,
                    TrainId(i),
                    previous,
                    t.receiver,
                    train.position(),
                    &mut self.beacons,
                );
            }
            t.score.record(train, time, driver, controls);
            // SignalSection.cs records the aspect before the train enters
            // and turns its own section red. Exclude its sole occupancy.
            let section = self
                .route
                .sections
                .partition_point(|s| s.position.0 <= train.position());
            let section_limit = self.route.sections[..section]
                .iter()
                .rposition(|s| !s.invisible)
                .and_then(|n| {
                    self.route
                        .settings
                        .signal_speeds
                        .get(&self.signals[n].aspect_for(TrainId(i)))
                })
                .copied()
                .unwrap_or(f64::INFINITY);
            // SpeedLimit.cs keeps the minimum until the rear has cleared.
            let rear = train.position() - train.length();
            let end = self
                .limits
                .partition_point(|&(x, _, _)| x <= train.position());
            let mut limit = section_limit;
            for &(x, rail, speed) in self.limits[..end].iter().rev() {
                if rail == train.projected_rail(&self.switches, x) {
                    limit = limit.min(speed);
                    if x <= rear {
                        break;
                    }
                }
            }
            t.score.update(
                train,
                &self.route.stations,
                time,
                limit,
                section_limit == 0.,
            );
        }
        if self.collisions {
            self.resolve_contacts();
        }
        for service in &mut self.intervals {
            service.advance(
                self.route,
                time + STEP,
                &self.switches,
                &self.signals,
                &self.traffic,
            )?;
        }
        self.ticks = self.ticks.saturating_add(1);
        for (id, target) in scheduled {
            let remainder = self.remainder;
            let start = self.start_time;
            let controls = self.jump(id, target)?;
            self.remainder = remainder;
            if id.0 == 0 {
                self.player_jump = Some(controls);
            } else {
                self.start_time = start;
            }
        }
        self.refresh();
        Ok(())
    }

    // CurrentRoute.UpdateSection: propagate free-section counts and aspect
    // numbers independently, since index and value sections can alternate.
    fn refresh(&mut self) {
        self.schedule.update(
            self.route,
            self.time(),
            self.traffic.first().map(|t| &t.train),
        );
        let mut free = None::<usize>;
        let mut next = None;
        let mut end = f64::INFINITY;
        let now = self.time();
        for (i, (section, sig)) in self
            .route
            .sections
            .iter()
            .zip(&mut self.signals)
            .enumerate()
            .rev()
        {
            let start = section.position.0;
            let prior = i
                .checked_sub(1)
                .and_then(|i| self.route.sections.get(i))
                .map_or(f64::NEG_INFINITY, |s| s.position.0);
            let in_block = |t: &Train| t.position() >= start && t.position() - t.length() < end;
            let mut occupants = self
                .traffic
                .iter()
                .enumerate()
                .filter(|(_, t)| in_block(&t.train))
                .map(|(i, _)| TrainId(i))
                .chain(
                    self.intervals
                        .iter()
                        .filter(|s| s.active && in_block(&s.train))
                        .map(|s| s.id),
                );
            let first = occupants.next();
            let scripted = self
                .schedule
                .vehicles
                .iter()
                .any(|v| v.rail == RailId(0) && v.front >= start && v.rear < end);
            sig.occupied = scripted || first.is_some();
            sig.sole_occupant = if !scripted && occupants.next().is_none() {
                first
            } else {
                None
            };
            if sig.occupied {
                sig.permission = false;
            }
            let permission = section.permissive
                && !sig.permission
                && self.traffic.iter().any(|t| {
                    matches!(t.driver, Driver::Manual(_))
                        && (prior..start).contains(&t.train.position())
                });
            let departure = section.departure.is_some_and(|idx| {
                self.traffic
                    .iter()
                    .filter(|t| t.train.position() < start)
                    .max_by(|a, b| a.train.position().total_cmp(&b.train.position()))
                    .is_some_and(|t| {
                        let ai = matches!(t.driver, Driver::Automatic);
                        t.train
                            .next_stop(&self.route.stations, ai)
                            .is_some_and(|(j, s, stop)| {
                                j == idx
                                    && (t.train.position() < stop.position.0 - stop.backward
                                        || now
                                            < s.departure
                                                .map(|d| d - 15.)
                                                .or(s.arrival)
                                                .unwrap_or(-15.)
                                        || (!ai
                                            && s.kind != StationType::Normal
                                            && s.departure.is_none()))
                            })
                    })
            });
            let blocked = sig.occupied || permission || departure;
            let clear_count = free.map(|n| n + 1);
            free = if blocked { Some(0) } else { clear_count };
            let aspects = &section.aspects;
            sig.clear_aspect = if section.value_based {
                next.and_then(|a| aspects.iter().find(|&&v| v > a))
                    .or_else(|| aspects.last())
            } else {
                clear_count
                    .and_then(|n| aspects.get(n))
                    .or_else(|| aspects.last())
            }
            .copied()
            .unwrap_or(0);
            sig.aspect = if !blocked {
                sig.clear_aspect
            } else if section.value_based {
                aspects.iter().min().copied().unwrap_or(0)
            } else {
                aspects.first().copied().unwrap_or(0)
            };
            sig.limit = self
                .route
                .settings
                .signal_speeds
                .get(&sig.aspect)
                .copied()
                .unwrap_or(f64::INFINITY);
            sig.block_aspect = sig.aspect;
            next = Some(sig.aspect);
            end = start;
        }
    }
}

fn update_axles(
    train: &mut Train,
    route: &Route,
    switches: &mut [TrackSwitch],
    coefficient: f64,
    tunnels: &[(std::ops::Range<TrackDistance>, f64)],
) -> Result<(), SimError> {
    for car in &mut train.cars {
        let center = car.center + car.speed * STEP;
        let [rear, front] = car.spec.body.axles;
        let mut axles = [Axle::default(); 2];
        for (i, offset) in [front, rear].into_iter().enumerate() {
            let z = center + offset;
            let follower = &mut car.followers[i];
            if follower.advance(switches, z) && car.enable_derailments {
                car.roll.derailed = true;
            }
            axles[i] = sample(route, follower.rail, z)?;
        }
        let factor = tunnels
            .iter()
            .find(|(r, _)| r.contains(&TrackDistance(center)))
            .map_or(1., |(_, f)| *f);
        car.track = Track {
            axles,
            gravity: route.settings.gravity.unwrap_or(9.80665),
            gauge: route.track.gauge().0,
            curve_coefficient: coefficient.max(0.),
            tunnel_drag_factor: factor.max(0.),
        };
    }
    Ok(())
}

fn sample(route: &Route, rail: RailId, x: f64) -> Result<Axle, SimError> {
    let f = switches::geometry(route, rail, x).follow(TrackDistance(x), true)?;
    Ok(Axle {
        direction_y: f.orientation.direction.y,
        up_y: f.orientation.up.y,
        adhesion: f.adhesion,
        density: density(&route.settings, f.position.0.y),
        radius: f.radius,
        cant: f.cant,
    })
}

// RouteManager2/Climate/Atmosphere.cs 20–116.
fn density(s: &Settings, y: f64) -> f64 {
    let lapse = -0.0065;
    let molar = 0.0289644;
    let gas = 8.31447;
    let elevation = s.elevation.unwrap_or(0.);
    let sea_t = (s.kelvin.unwrap_or(293.15) - lapse * elevation).max(1.);
    let exponent = s.gravity.unwrap_or(9.80665) * molar / (gas * lapse);
    let sea_p = (s.pressure_pa.unwrap_or(101325.)
        * (1. + lapse * elevation / sea_t).powf(exponent))
    .max(0.001);
    let temperature = (sea_t + lapse * y).max(1.);
    let pressure = (sea_p * (1. + lapse * y / sea_t).powf(-exponent)).max(0.001);
    (pressure * molar / (gas * temperature)).max(0.001)
}

// RouteManager2/Events/DestinationChange.cs. The lead beacon receiver
// triggers the sign change, including when the player is driven by ATO.
struct Destination {
    position: f64,
    kind: i32,
    next: i32,
    previous: i32,
    once: bool,
    consumed: bool,
}

fn update_destination(
    events: &mut [Destination],
    id: TrainId,
    from: f64,
    to: f64,
    value: &mut i32,
) {
    if events.is_empty() || from == to {
        return;
    }
    let forward = from < to;
    let boundary = |x| events.partition_point(|e| e.position < x || (forward && e.position == x));
    let (a, b) = (boundary(from), boundary(to));
    let events = &mut events[a.min(b)..a.max(b)];
    let change = |event: &mut Destination| {
        // The player is added before the AI traffic in openbve-app.
        if event.consumed || (event.kind == -1 && id.0 == 0) || (event.kind == 1 && id.0 != 0) {
            return;
        }
        let code = if forward { event.next } else { event.previous };
        if code != -1 {
            *value = code;
        }
        event.consumed = event.once;
    };
    if forward {
        events.iter_mut().for_each(change);
    } else {
        events.iter_mut().rev().for_each(change);
    }
}

fn detect(
    route: &Route,
    signals: &[Signal],
    train: TrainId,
    from: f64,
    to: f64,
    front: f64,
    out: &mut Vec<Beacon>,
) {
    if from == to {
        return;
    }
    let location = |e: &openbve_formats::route::PlacedEvent| {
        route
            .track
            .elements()
            .get(e.element.0)
            .map_or(e.position.0, |p| p.start.0 + e.delta)
    };
    // Track.TrackFollower.CheckEvents excludes the old position in both directions.
    let boundary = |x| {
        route.events.partition_point(|e| {
            if from < to {
                location(e) <= x
            } else {
                location(e) < x
            }
        })
    };
    let left = boundary(from);
    let right = boundary(to);
    let Some(events) = route.events.get(left.min(right)..left.max(right)) else {
        return;
    };
    let mut fire = |e: &openbve_formats::route::PlacedEvent| {
        if let Event::Transponder {
            kind,
            data,
            mut section,
            clip,
            ..
        } = e.kind
        {
            // Jump moves the front in one-metre increments. Resolve
            // section distances at each crossing instead of the final stop.
            let delta = to - from;
            let front = if delta.abs() > 1. {
                let step = (location(e) - from).abs().ceil().min(delta.abs());
                front - delta + step.copysign(delta)
            } else {
                front
            };
            // Plugin.UpdateBeacon resolves -1 to the next stop aspect.
            if section == -1 {
                section = route
                    .sections
                    .iter()
                    .zip(signals)
                    .position(|(s, a)| s.position.0 > front && a.aspect_for(train) == 0)
                    .unwrap_or(signals.len()) as i32
                    + 1;
            } else if clip
                && section > 0
                && section as usize <= signals.len()
                && let Some(i) = route
                    .sections
                    .iter()
                    .zip(signals)
                    .take(section as usize)
                    .position(|(s, a)| s.position.0 >= location(e) && a.aspect == 0)
            {
                section = i as i32 + 1;
            }
            let idx = usize::try_from(section).ok().and_then(|n| n.checked_sub(1));
            out.push(Beacon {
                train,
                position: TrackDistance(location(e)),
                kind,
                data,
                section,
                aspect: idx.map(|i| signals.get(i).map_or(0, |s| s.aspect_for(train))),
                distance: idx
                    .and_then(|i| route.sections.get(i))
                    .map(|s| s.position.0 - front),
            });
        }
    };
    if from < to {
        events.iter().for_each(fire);
    } else {
        events.iter().rev().for_each(&mut fire);
    }
}

// AI.SimpleHuman.cs 474–609, 779–899. Use the same stopping-distance
// envelope with deterministic tick feedback instead of random driver reaction.
impl Train {
    fn drive(
        &self,
        id: TrainId,
        route: &Route,
        signals: &[Signal],
        traffic: &[Traffic],
        switches: &[TrackSwitch],
    ) -> Controls {
        use openbve_formats::train::BrakeSystem;
        let service = self.dat.performance.deceleration.max(0.);
        let air = self.dat.brake.system == BrakeSystem::AutomaticAir;
        let full = if air { 2 } else { self.dat.handles.brake };
        let hold = Controls {
            brake: full,
            ..Default::default()
        };
        if !self.doors.secured()
            || matches!(self.station, StationState::Boarding { .. })
            || service == 0.
        {
            return hold;
        }
        let x = self.position();
        let v = self.speed();
        let mut limit = route.settings.ai_speed;
        let mut target = self
            .next_stop(&route.stations, true)
            .map_or(f64::INFINITY, |(_, _, s)| s.position.0 - x);
        // AI.SimpleHuman.cs:927-954 releases the pass-through braking
        // demand inside the final 25 m.
        if let Some(stop) = self.slow_pass
            && stop - x > 25.
        {
            target = target.min(stop - x);
        }
        let mut approach = f64::INFINITY;
        let rate = if air { 0.4 } else { 0.5 } * service;
        for e in &route.events {
            let distance = e.position.0 - x;
            match e.kind {
                Event::Limit { rail, speed, .. }
                    if rail == self.projected_rail(switches, e.position.0) =>
                {
                    if distance <= 0. {
                        limit = speed.min(route.settings.ai_speed);
                    } else {
                        approach = approach.min((speed * speed + 2. * rate * distance).sqrt());
                    }
                }
                Event::Buffer {
                    rail,
                    affects_ai: true,
                } if distance > 0. && rail == self.projected_rail(switches, e.position.0) => {
                    target = target.min(distance)
                }
                _ => {}
            }
        }
        let mut current = f64::INFINITY;
        for (s, sig) in route.sections.iter().zip(signals) {
            let distance = s.position.0 - x;
            if s.invisible {
                continue;
            }
            if distance <= 0. {
                current = route
                    .settings
                    .signal_speeds
                    .get(&sig.aspect_for(id))
                    .copied()
                    .unwrap_or(f64::INFINITY);
                continue;
            }
            if sig.limit == 0. {
                let gap = if target < distance {
                    1.
                } else if v > 9.72222222222222 {
                    55.
                } else {
                    35.
                };
                target = target.min(distance - gap);
                break;
            }
            approach = approach.min((sig.limit * sig.limit + 2. * rate * distance).sqrt());
        }
        for t in traffic {
            if t.train.position() > x
                && self.projected_rail(switches, t.train.position()) == t.train.front_rail()
            {
                target = target.min(t.train.position() - t.train.length() - x - 1.);
            }
        }
        if target <= 0. {
            return hold;
        }
        let envelope = (2. * rate * target)
            .sqrt()
            .min(limit)
            .min(current)
            .min(approach);
        let step = service / f64::from(full.max(1));
        let dec = v * v / (2. * target);
        let demand = if dec >= rate && v > 0. {
            dec
        } else if v > envelope {
            v - envelope
        } else {
            0.
        };
        if demand > 0. {
            let brake = if air && -self.acceleration >= demand {
                1
            } else if air {
                2
            } else {
                (demand / step).ceil() as u32
            };
            return Controls {
                brake: brake.min(full),
                ..Default::default()
            };
        }
        let cruise = 0.2 * service;
        let power = if v + cruise < envelope && (dec < cruise || v < cruise) {
            self.dat.handles.power
        } else {
            0
        };
        Controls {
            power,
            ..Default::default()
        }
    }
}
