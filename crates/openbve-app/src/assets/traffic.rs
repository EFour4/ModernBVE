//! Scripted track-following consists use their own animated state, rail and
//! door inputs. Only the player's train is allowed to load an ATS worker.
use super::*;
use openbve_formats::route::ScriptedService;
use openbve_math::{TrackDistance, pivot_axles};
use openbve_sim::traffic::{TrafficState, sample};
use std::cell::Cell;

struct Body {
    offset: f64,
    axles: [f64; 2],
    reversed: bool,
    instances: Vec<Instance>,
    previous: Cell<Option<Pose>>,
}
pub(super) struct Service {
    index: usize,
    bodies: Vec<Body>,
    length: f64,
    start: Cell<Option<f64>>,
    last: Cell<Option<TrafficState>>,
}

impl Assets {
    pub(super) fn mark_traffic(&self, route: &Route, center: f64, mark: &mut impl FnMut(&Model)) {
        for train in &self.traffic {
            // A page can include entire connecting tram networks. Give
            // services sharing a local station stop the same priority as
            // the platform. Other stock follows normal scenery budgeting.
            let Some(service) = route.settings.services.get(train.index) else {
                continue;
            };
            if !service.stops.iter().any(|p| {
                (p.position.0 - center).abs() <= travel_margin(self.viewing.metres())
                    && route.stations.iter().flat_map(|s| &s.stops).any(|s| {
                        (s.position.0 - p.position.0).abs() <= route.settings.config.interval.0
                    })
            }) {
                continue;
            }
            for car in &train.bodies {
                for part in &car.instances {
                    mark(&part.model)
                }
            }
        }
    }
    pub(super) fn load_traffic(&mut self, atlas: &mut MeshAtlas, r: &Route, center: f64) {
        let radius = page_reserve(self.viewing.metres()) + self.viewing.metres() + CASTER_MARGIN;
        for (index, service) in r.settings.services.iter().enumerate() {
            if service.stops.iter().all(|s| s.position.0 < center - radius) {
                continue;
            }
            if let Err(e) = self.add_service(atlas, index, service, center + radius) {
                self.textures
                    .report
                    .failed(&service.directory.display().to_string(), e.as_ref());
            }
        }
        if !r.settings.scripted_trains.is_empty() {
            crate::debug::info(
                "sim",
                format!(
                    "TFO page {} of {} XML services at {center:.1} m",
                    self.traffic.len(),
                    r.settings.scripted_trains.len()
                ),
            );
        }
    }
    fn add_service(
        &mut self,
        atlas: &mut MeshAtlas,
        index: usize,
        service: &ScriptedService,
        end: f64,
    ) -> Result<()> {
        let mut train = service.consist()?;
        let full_length = train
            .cars
            .iter()
            .map(|c| c.length + c.coupler.distances.iter().sum::<f64>() * 0.5)
            .sum::<f64>();
        if service
            .stops
            .iter()
            .all(|s| s.position.0 - full_length > end)
        {
            return Ok(());
        }
        if service.reversed {
            train.cars.reverse()
        }
        let mut bodies = Vec::new();
        let mut length = 0.;
        for car in train.cars {
            let offset = -length - car.length * 0.5;
            let instances = car
                .body
                .object
                .as_ref()
                .filter(|p| self.cache(atlas, p))
                .and_then(|p| self.models.get(p))
                .into_iter()
                .flatten()
                .map(|m| Instance::new(m, 0.))
                .collect();
            let [a, b] = car.body.axles;
            bodies.push(Body {
                offset,
                axles: if service.reversed { [-b, -a] } else { [a, b] },
                reversed: service.reversed ^ car.body.reversed,
                instances,
                previous: Cell::default(),
            });
            length += car.length + car.coupler.distances.iter().sum::<f64>() * 0.5;
        }
        anyhow::ensure!(
            bodies.iter().any(|b| !b.instances.is_empty()),
            "no scripted train exterior"
        );
        self.traffic.push(Service {
            index,
            bodies,
            length,
            start: Cell::default(),
            last: Cell::default(),
        });
        Ok(())
    }
}
impl Body {
    fn pose(&self, r: &Route, s: &ScriptedService, state: TrafficState) -> Option<Pose> {
        let axle = |x: f64| {
            let offset = self.offset + x;
            let id = state.axle_rail(s, offset);
            let z = state.front.0 + offset;
            let track = if id.0 == 0 {
                &r.track
            } else {
                let tracks = r.secondary.get(&id)?;
                tracks
                    .iter()
                    .rev()
                    .find(|t| t.elements().first().is_some_and(|e| e.start.0 <= z))
                    .or_else(|| tracks.first())?
            };
            track.follow(TrackDistance(z), false).ok()
        };
        let [a, b] = self.axles;
        let (rear, front) = (axle(a)?, axle(b)?);
        let frame = Orientation64::from_direction_up(front.position.0 - rear.position.0, DVec3::Y)?;
        let (mid, mut orientation) = pivot_axles(
            WorldPos64((front.position.0 + rear.position.0) * 0.5),
            frame,
            front.gauge,
            front.cant,
            rear.cant,
            Radians64(0.),
        );
        let position = WorldPos64(mid.0 - orientation.direction * ((a + b) * 0.5));
        if self.reversed {
            orientation.direction *= -1.;
            orientation.side *= -1.;
        }
        Some(Pose {
            position,
            orientation,
        })
    }
}
impl Playback {
    pub(super) fn continue_traffic(&mut self, previous: &Self) {
        for service in &mut self.traffic {
            if let Some(old) = previous.traffic.iter().find(|s| s.index == service.index) {
                service.start.set(old.start.get());
            }
        }
    }
    pub(super) fn reset_traffic_for_jump(&mut self) {
        for service in &mut self.traffic {
            service.start.set(None);
            service.last.set(None);
            for body in &mut service.bodies {
                body.previous.set(None);
                for instance in &mut body.instances {
                    instance.reset_animation();
                }
            }
        }
    }
    pub fn traffic_state(&self) -> Vec<serde_json::Value> {
        self.traffic.iter().filter_map(|t|{
            let v=t.last.get()?;
            Some(serde_json::json!({"index":t.index,"rail":v.rail.0,"front_m":v.front.0,"speed_kmh":v.speed*3.6,"doors":v.doors,"cars":t.bodies.len()}))
        }).collect()
    }
    pub fn append_traffic<'a>(
        &'a self,
        r: &Route,
        ctx: &Inputs,
        z: f64,
        out: &mut Vec<Draw<'a>>,
    ) -> Result<()> {
        for train in &self.traffic {
            let Some(s) = r.settings.services.get(train.index) else {
                continue;
            };
            let [lo, hi] = s.appearance;
            if ctx.time < s.start {
                train.start.set(None);
                train.last.set(None);
                continue;
            }
            let start = if let Some(t) = train.start.get() {
                t
            } else {
                if ctx.position < lo.0 || (hi.0 > lo.0 && ctx.position > hi.0) {
                    continue;
                }
                let t = if lo.0 == 0. && hi.0 == 0. {
                    s.start
                } else {
                    ctx.time
                };
                train.start.set(Some(t));
                t
            };
            let state = ctx
                .services
                .get(train.index)
                .copied()
                .unwrap_or_else(|| sample(s, ctx.time - start + s.start));
            train.last.set(state);
            let Some(state) = state else { continue };
            let front = state.front.0;
            for body in &train.bodies {
                let pos = front + body.offset;
                if (pos - z).abs() > self.viewing.metres() + CASTER_MARGIN {
                    body.previous.set(None);
                    continue;
                }
                let Some(current) = body.pose(r, s, state) else {
                    continue;
                };
                let prev = body.previous.replace(Some(current));
                let mut inputs = ctx.car(r, pos, current);
                inputs.train = None;
                inputs.panel = None;
                inputs.detached = true;
                inputs.position = front;
                inputs.distance = 0.;
                inputs.doors = state.doors;
                inputs.traffic_target = state.target;
                inputs.speed = state.speed;
                inputs.acceleration = state.acceleration;
                inputs.cars = train.bodies.len();
                inputs.length = train.length;
                inputs.destination = -1;
                inputs.snapshot |= prev.is_none();
                for part in &body.instances {
                    part.append(
                        &inputs,
                        Placement::Moving {
                            current,
                            previous: prev.unwrap_or(current),
                        },
                        out,
                        None,
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_opposing_service_has_eight_visible_cars_on_rail_one() -> Result<()> {
        let Some(path) = std::env::var_os("OPENBVE_TMLDN_ROUTE") else {
            return Ok(());
        };
        let route = openbve_formats::route::read_route(Path::new(&path), None, 1)?;
        let mut assets = Assets::default();
        assets.load_traffic(&mut MeshAtlas::default(), &route, 999.5);
        let playback = assets.playback();
        let ctx = Inputs {
            time: 27750.,
            position: 999.5,
            ..Default::default()
        };
        let mut draws = Vec::new();
        playback.append_traffic(&route, &ctx, 999.5, &mut draws)?;
        let train = playback
            .traffic
            .iter()
            .find(|t| {
                t.last
                    .get()
                    .is_some_and(|s| s.rail == RailId(1) && s.front.0 == 999.5)
            })
            .context("TFO arrival")?;
        assert_eq!(train.bodies.len(), 8);
        assert!(train.bodies.iter().all(|c| {
            c.previous
                .get()
                .is_some_and(|p| (p.position.0.x - 20.4).abs() < 0.1)
                && !c.instances.is_empty()
        }));
        assert!(!draws.is_empty());
        Ok(())
    }
}
