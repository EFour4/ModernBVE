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
        assert!(sample(&train, 27611.).is_some_and(|s| s.front.0 == 2874.5 && s.speed == -10.));
        assert!(sample(&train, 27719.).is_some_and(|s| s.speed < 0. && s.doors == [0.; 2]));
        assert!(
            sample(&train, 27750.).is_some_and(|s| s.front == b.position
                && s.doors == [1., 0.]
                && s.rail == RailId(1))
        );
        assert!(
            sample(&train, 27905.).is_some_and(|s| s.front == b.position && s.doors == [0.; 2])
        );
        assert!(sample(&train, 28004.).is_none());
    }
}
#[derive(Debug, Clone, Copy)]
pub struct TrafficState {
    pub front: TrackDistance,
    pub speed: f64,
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
        let here = |distance: f64, speed: f64, doors| {
            Some(TrafficState {
                front: TrackDistance(p.position.0 + direction * distance),
                speed: direction * speed,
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
            let mut state = here(0., 0., open.map(|v| if v { fraction } else { 0. }))?;
            if operate && elapsed <= doors.open_seconds + p.dwell {
                state.target = open
            }
            return Some(state);
        }
        elapsed -= dwell;
        let Some(next) = service.stops.get(i + 1) else {
            return here(0., 0., [0.; 2]);
        };
        let distance = (next.position.0 - p.position.0).abs();
        if distance == 0. {
            continue;
        }
        let v = p.target;
        if v <= 0. {
            return here(0., 0., [0.; 2]);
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
            let (x, speed) = if elapsed < rise {
                let s = u + (v - u) * elapsed / rise;
                (0.5 * (s + u) * elapsed, s)
            } else if elapsed > total - fall {
                let left = total - elapsed;
                let s = w + (v - w) * left / fall;
                (distance - 0.5 * (s + w) * left, s)
            } else {
                (up + v * (elapsed - rise), v)
            };
            return here(x, speed, [0.; 2]);
        }
        elapsed -= total;
        mileage += distance;
    }
    None
}
