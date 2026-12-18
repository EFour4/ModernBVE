//! RouteManager2/Tracks/Switch.cs, Events/Switch.cs and CSV/RW ApplyRouteData.
use super::*;
use openbve_math::{Track as Geometry, TrackDirection};

#[derive(Debug, Clone)]
pub struct TrackSwitch {
    pub position: f64,
    /// Toe rail and diverging rail, in authored order. SwitchT reverses
    /// both the track and name arrays internally, preserving this pairing.
    pub rail: RailId,
    pub other: RailId,
    pub selected: RailId,
    pub fixed: bool,
    pub trailing: bool,
    pub name: String,
    pub tracks: [String; 2],
    pub run_through: bool,
}

impl TrackSwitch {
    pub(super) fn collect(route: &Route) -> Vec<Self> {
        let mut switches = Vec::new();
        for event in &route.events {
            let Event::Switch {
                rail,
                other,
                initial,
                fixed,
                trailing,
                name,
                tracks,
                ..
            } = &event.kind
            else {
                continue;
            };
            // A switch is attached at delta zero on its block. SpringReturn
            // is parsed but never passed to the C# runtime switch constructor.
            let position = route
                .track
                .elements()
                .get(event.element.0)
                .map_or(event.position.0, |e| e.start.0 + event.delta);
            let selected = if *initial == *rail || *initial == *other {
                *initial
            } else if *trailing {
                *other
            } else {
                *rail
            };
            switches.push(Self {
                position,
                rail: *rail,
                other: *other,
                selected,
                fixed: *fixed,
                trailing: *trailing,
                name: name.clone(),
                tracks: tracks.clone(),
                run_through: false,
            });
        }
        // CsvRw blocks have a single slot per toe; a later assignment
        // replaces an earlier one before switch events are installed.
        switches.sort_by(|a, b| a.position.total_cmp(&b.position).then(a.rail.cmp(&b.rail)));
        switches.dedup_by(|b, a| {
            if a.position != b.position || a.rail != b.rail {
                return false;
            }
            std::mem::swap(a, b);
            true
        });
        switches
    }

    fn cross(&self, current: &mut RailId, forward: bool) -> bool {
        // The event exists on both connected rails, never on adjacent tracks.
        if *current != self.rail && *current != self.other {
            return false;
        }
        if forward != self.trailing {
            *current = self.selected;
            false
        } else {
            let against = *current != self.selected && *current != self.rail;
            *current = self.rail;
            against
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Follower {
    pub(crate) rail: RailId,
    position: f64,
}

impl Follower {
    fn origin(route: &Route) -> Self {
        Self {
            position: if route.track.direction == TrackDirection::Reverse {
                f64::INFINITY
            } else {
                f64::NEG_INFINITY
            },
            rail: RailId(0),
        }
    }

    // TrackFollower.CheckEvents excludes the old endpoint, includes the new
    // one and traverses events in reverse order on backward moves.
    fn crossed(self, switches: &[TrackSwitch], to: f64) -> std::ops::Range<usize> {
        if to >= self.position {
            switches.partition_point(|s| s.position <= self.position)
                ..switches.partition_point(|s| s.position <= to)
        } else {
            switches.partition_point(|s| s.position < to)
                ..switches.partition_point(|s| s.position < self.position)
        }
    }

    fn project(mut self, switches: &[TrackSwitch], to: f64) -> Self {
        let group = &switches[self.crossed(switches, to)];
        if to >= self.position {
            for s in group {
                s.cross(&mut self.rail, true);
            }
        } else {
            for s in group.iter().rev() {
                s.cross(&mut self.rail, false);
            }
        }
        self.position = to;
        self
    }

    pub(super) fn advance(&mut self, switches: &mut [TrackSwitch], to: f64) -> bool {
        if self.position == to || switches.is_empty() {
            self.position = to;
            return false;
        }
        let forward = to > self.position;
        let mut against = false;
        let mut crossed = self.crossed(switches, to);
        while let Some(i) = if forward {
            crossed.next()
        } else {
            crossed.next_back()
        } {
            let point = &mut switches[i];
            if point.cross(&mut self.rail, forward) {
                point.run_through = true;
                against = true;
            }
        }
        self.position = to;
        against
    }
}

pub(super) fn initialize(train: &mut Train, route: &Route, switches: &[TrackSwitch]) {
    train.reverse_route = route.track.direction == TrackDirection::Reverse;
    let origin = Follower::origin(route);
    for car in &mut train.cars {
        let [rear, front] = car.axle_offsets();
        car.followers = [front, rear].map(|offset| origin.project(switches, car.center + offset));
    }
}

pub(super) fn geometry(route: &Route, rail: RailId, position: f64) -> &Geometry {
    if rail.0 != 0
        && let Some(spans) = route.secondary.get(&rail)
    {
        let end = spans.partition_point(|span| {
            span.elements()
                .first()
                .is_some_and(|e| e.start.0 <= position)
        });
        if let Some(span) = spans[..end].last()
            && span
                .elements()
                .last()
                .is_some_and(|e| position <= e.start.0)
        {
            return span;
        }
    }
    &route.track
}

impl Train {
    pub(super) fn projected_rail(&self, switches: &[TrackSwitch], position: f64) -> RailId {
        if switches.is_empty() {
            return RailId(0);
        }
        self.cars
            .iter()
            .flat_map(|c| c.followers)
            .min_by(|a, b| {
                (a.position - position)
                    .abs()
                    .total_cmp(&(b.position - position).abs())
            })
            .map_or(RailId(0), |f| f.project(switches, position).rail)
    }
}

impl<'a> World<'a> {
    pub fn switches(&self) -> &[TrackSwitch] {
        &self.switches
    }

    pub fn toggle_switch(&mut self, index: usize) -> bool {
        let Some(s) = self.switches.get_mut(index) else {
            return false;
        };
        if s.fixed {
            return false;
        }
        s.selected = if s.selected == s.rail {
            s.other
        } else {
            s.rail
        };
        s.run_through = false;
        true
    }

    /// Follow the current player's closest axle for camera and consist
    /// sampling. Switches thrown behind a train cannot move it sideways.
    pub fn rail_at(&self, position: f64) -> RailId {
        if self.switches.is_empty() || !position.is_finite() {
            return RailId(0);
        }
        self.traffic.first().map_or_else(
            || {
                Follower::origin(self.route)
                    .project(&self.switches, position)
                    .rail
            },
            |t| t.train.projected_rail(&self.switches, position),
        )
    }

    pub fn track_for(&self, rail: RailId, position: f64) -> &'a Geometry {
        geometry(self.route, rail, position)
    }

    pub fn track_at(&self, position: f64) -> &'a Geometry {
        self.track_for(self.rail_at(position), position)
    }
}
