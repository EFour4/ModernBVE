//! Absolute-time playback of Route.TfoXML trains. Based on Studio bve-core
//! traffic.rs (LICENSE-Studio-MIT) and TrainManager/TrackFollowingObject/AI.
//! Sampling by route clock also reconstructs a service after a station jump.
use crate::{Doors, service::sides};
use openbve_formats::route::{RailId, ScriptedService};
use openbve_math::TrackDistance;

#[cfg(test)]
mod tests {
    use super::*;
    use openbve_formats::route::{Side, TravelPoint};
    #[test]
    fn incoming_train_reaches_the_opposite_platform_before_its_screens_open() {
        let a = TravelPoint {
            position: TrackDistance(2924.5),
            rail: RailId(1),
            direction: Some(-1),
            doors: Side::None,
            dwell: 17.,
            accelerate: 1.,
            decelerate: 0.,
            target: 70. / 3.6,
            passing: 0.,
        };
        let b = TravelPoint {
            position: TrackDistance(999.5),
            direction: Some(1),
            doors: Side::Left,
            dwell: 180.,
            accelerate: 0.,
            decelerate: 1.,
            target: 0.,
            ..a
        };
        let train = ScriptedService {
            directory: Default::default(),
            reversed: false,
            start: 27584.,
            lifetime: 420.,
            appearance: [TrackDistance(0.); 2],
            stops: vec![a, b],
        };
        assert!(sample(&train, 27583.).is_none());
        assert!(
            sample(&train, 27611.)
                .is_some_and(|s| s.front.0 == 2874.5 && s.speed == -10. && s.acceleration == 1.)
        );
        assert!(
            sample(&train, 27650.)
                .is_some_and(|s| (s.speed + 70. / 3.6).abs() < 1e-9 && s.acceleration == 0.)
        );
        assert!(
            sample(&train, 27719.)
                .is_some_and(|s| s.speed < 0. && s.acceleration == -1. && s.doors == [0.; 2])
        );
        assert!(sample(&train, 27750.).is_some_and(|s| s.front == b.position
            && s.acceleration == 0.
            && s.doors == [1., 0.]
            && s.rail == RailId(1)));
        assert!(
            sample(&train, 27905.).is_some_and(|s| s.front == b.position
                && s.acceleration == 0.
                && s.doors == [0.; 2])
        );
        assert!(sample(&train, 28004.).is_none());
    }
}
#[derive(Debug, Clone, Copy)]
pub struct TrafficState {
    pub front: TrackDistance,
    pub speed: f64,
    /// Signed along the travel direction (> 0 accelerating, < 0 braking),
    /// matching TrackFollowingObjectAI.Trigger CurrentAverageAcceleration.
    pub acceleration: f64,
    pub rail: RailId,
    pub doors: [f64; 2],
    pub target: [bool; 2],
    mileage: f64,
    direction: f64,
}

impl TrafficState {
    /// TrackFollowingObject.AI.SetRailIndex looks up each axle independently.
    pub fn axle_rail(self, service: &ScriptedService, offset: f64) -> RailId {
        let mut remaining = self.mileage + self.direction * offset;
        let mut rail = service.stops.first().map_or(self.rail, |s| s.rail);
        for pair in service.stops.windows(2) {
            remaining -= (pair[1].position.0 - pair[0].position.0).abs();
            if remaining < 0. {
                break;
            }
            rail = pair[1].rail;
        }
        rail
    }
}
pub fn sample(service: &ScriptedService, seconds: f64) -> Option<TrafficState> {
    let mut elapsed = seconds - service.start;
    if elapsed < 0. || (service.lifetime > 0. && elapsed >= service.lifetime) {
        return None;
    }
    let doors = Doors::default();
    let mut direction = 1.;
    let mut mileage = 0.;
    for (i, p) in service.stops.iter().enumerate() {
        if let Some(d) = p.direction {
            direction = f64::from(d)
        }
        let here = |distance: f64, speed: f64, acceleration: f64, doors| {
            Some(TrafficState {
                front: TrackDistance(p.position.0 + direction * distance),
                speed: direction * speed,
                acceleration,
                rail: p.rail,
                doors,
                target: [false; 2],
                mileage: mileage + distance,
                direction,
            })
        };
        let open = sides(p.doors);
        let operate = open.contains(&true);
        let dwell = p.dwell
            + if operate {
                doors.open_seconds + doors.close_seconds
            } else {
                0.
            };
        if elapsed < dwell {
            let fraction = (elapsed / doors.open_seconds)
                .min((dwell - elapsed) / doors.close_seconds)
                .clamp(0., 1.);
            let mut state = here(0., 0., 0., open.map(|v| if v { fraction } else { 0. }))?;
            if operate && elapsed <= doors.open_seconds + p.dwell {
                state.target = open
            }
            return Some(state);
        }
        elapsed -= dwell;
        let Some(next) = service.stops.get(i + 1) else {
            return here(0., 0., 0., [0.; 2]);
        };
        let distance = (next.position.0 - p.position.0).abs();
        if distance == 0. {
            continue;
        }
        let v = p.target;
        if v <= 0. {
            return here(0., 0., 0., [0.; 2]);
        }
        // SetupTravelData reserves the acceleration and braking distances.
        // For overlapping ramps the reference reassigns half the leg to each.
        let (u, w) = (p.passing, next.passing);
        let delta = |a: f64, b: f64, rate: f64| if rate > 0. { (a - b) / rate } else { 0. };
        let mut rise = delta(v, u, p.accelerate);
        let mut fall = delta(v, w, next.decelerate);
        let mut up = 0.5 * (v + u) * rise;
        let mut down = 0.5 * (v + w) * fall;
        if up + down > distance {
            up = 0.5 * distance;
            down = up;
            rise = distance / (v + u);
            fall = distance / (v + w);
        }
        let total = rise + fall + (distance - up - down) / v;
        if elapsed < total {
            let (x, speed, acceleration) = if rise > 0. && elapsed < rise {
                let s = u + (v - u) * elapsed / rise;
                (0.5 * (s + u) * elapsed, s, (v - u) / rise)
            } else if fall > 0. && elapsed > total - fall {
                let left = total - elapsed;
                let s = w + (v - w) * left / fall;
                (distance - 0.5 * (s + w) * left, s, (w - v) / fall)
            } else {
                (up + v * (elapsed - rise), v, 0.)
            };
            return here(x, speed, acceleration, [0.; 2]);
        }
        elapsed -= total;
        mileage += distance;
    }
    None
}

/// Occupied interval on one rail in route coordinates. Front is the higher end
/// even while reversing. Signed speed is in metres per second.
#[derive(Clone, Copy, Debug)]
pub struct Vehicle {
    pub rear: f64,
    pub front: f64,
    pub speed_mps: f64,
    pub rail: RailId,
}
impl Vehicle {
    pub(crate) fn train(t: &crate::Train) -> Self {
        Self {
            front: t.position(),
            rear: t.position() - t.length(),
            speed_mps: t.speed(),
            rail: t.front_rail(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Timetable {
    lengths: Vec<f64>,
    starts: Vec<Option<f64>>,
    pub states: Vec<Option<TrafficState>>,
    pub vehicles: Vec<Vehicle>,
    markers: Vec<(f64, f64)>,
}
impl Timetable {
    pub fn new(route: &openbve_formats::route::Route) -> Self {
        let mut lengths = std::collections::HashMap::new();
        let lengths = route
            .settings
            .services
            .iter()
            .map(|s| {
                *lengths
                    .entry(&s.directory)
                    .or_insert_with(|| match s.consist() {
                        Ok(c) => c
                            .cars
                            .iter()
                            .enumerate()
                            .map(|(i, car)| {
                                car.length
                                    + if i + 1 < c.cars.len() {
                                        car.coupler.distances.iter().sum::<f64>() * 0.5
                                    } else {
                                        0.
                                    }
                            })
                            .sum(),
                        Err(e) => {
                            eprintln!("TFO {}: {e}", s.directory.display());
                            0.
                        }
                    })
            })
            .collect::<Vec<f64>>();
        let mut markers = Vec::new();
        for e in &route.events {
            if let openbve_formats::route::Event::PreTrain(mut time) = e.kind {
                let mut x = e.position.0;
                if let Some(&(t, p)) = markers.last() {
                    if time <= t {
                        time = t + 1.;
                    }
                    if x <= p {
                        x = p + 1.;
                    }
                }
                markers.push((time, x));
            }
        }
        Self {
            starts: vec![None; lengths.len()],
            lengths,
            markers,
            ..Default::default()
        }
    }
    pub fn clear_arrival(
        &mut self,
        route: &openbve_formats::route::Route,
        player: &crate::Train,
        arrival: f64,
        departure: f64,
    ) -> f64 {
        if self.lengths.is_empty() || departure <= arrival {
            return arrival;
        }
        let rear = player.position() - player.length();
        // Bound work even on malformed or multi-hour schedules.
        for elapsed in 0..=(departure - arrival).min(300.) as usize {
            let time = arrival + elapsed as f64;
            self.relocate();
            self.update(route, time, Some(player));
            if !self.vehicles.iter().any(|v| {
                v.rail == player.front_rail() && v.rear < player.position() && v.front > rear
            }) {
                if elapsed > 0 {
                    eprintln!("Station jump deferred {elapsed}s for platform clearance");
                }
                return time;
            }
        }
        eprintln!("No free platform within the jump window at {arrival}");
        arrival
    }
    pub fn relocate(&mut self) {
        self.starts.fill(None);
    }
    pub fn update(
        &mut self,
        route: &openbve_formats::route::Route,
        time: f64,
        player: Option<&crate::Train>,
    ) {
        self.states.clear();
        self.vehicles.clear();
        let Some(player) = player else { return };
        for (i, s) in route.settings.services.iter().enumerate() {
            let [lo, hi] = s.appearance.map(|z| z.0);
            if time >= s.start && player.position() >= lo && (hi <= lo || player.position() <= hi) {
                self.starts[i].get_or_insert(if lo == 0. && hi == 0. { s.start } else { time });
            }
            let state = self.starts[i].and_then(|start| sample(s, time - start + s.start));
            self.states.push(state);
            if let Some(state) = state {
                let front = state.front.0;
                let rear = front - self.lengths[i];
                let mut vehicle = Vehicle {
                    front,
                    rear,
                    rail: state.rail,
                    speed_mps: state.speed,
                };
                // A consist can straddle a rail change. Split at authored waypoints.
                let mut cuts = Vec::new();
                let mut travelled = 0.;
                for pair in s.stops.windows(2) {
                    travelled += (pair[1].position.0 - pair[0].position.0).abs();
                    let x = front + (travelled - state.mileage) * state.direction;
                    if x > rear && x < front && pair[0].rail != pair[1].rail {
                        cuts.push(x);
                    }
                }
                cuts.sort_by(|a, b| b.total_cmp(a));
                cuts.dedup();
                for x in cuts {
                    self.vehicles.push(Vehicle {
                        rear: x,
                        rail: state.axle_rail(s, (vehicle.front + x) * 0.5 - front),
                        ..vehicle
                    });
                    vehicle.front = x;
                }
                vehicle.rail = state.axle_rail(s, (vehicle.front + rear) * 0.5 - front);
                self.vehicles.push(vehicle);
            }
        }
        // Game.BogusPretrainAI moves the leading axle between ordered markers.
        if self.markers.last().is_some_and(|m| time <= m.0)
            && let Some(car) = player.cars().first()
        {
            let i = self
                .markers
                .partition_point(|m| m.0 < time)
                .saturating_sub(1);
            let (at, ap) = self.markers[i];
            let (bt, bp) = self.markers.get(i + 1).copied().unwrap_or((at, ap));
            let speed_mps = if bt > at && time >= at {
                (bp - ap) / (bt - at)
            } else {
                0.
            };
            let front =
                ap + (time - at) * speed_mps + car.spec.length * 0.5 - car.axle_offsets()[1];
            self.vehicles.push(Vehicle {
                front,
                rear: front - player.length(),
                rail: RailId(0),
                speed_mps,
            });
        }
    }
}
