//! Block state and separate incoming/outgoing rail offsets. Adapted from
//! Studio bve-core/src/route.rs resolve_rail_intent (LICENSE-Studio-MIT).
//! See CsvRwRouteParser.RouteData.CreateMissingBlocks and Namespaces/Track.
use super::*;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct RailId(pub i32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Both,
    None,
}
impl Side {
    pub(super) fn parse(v: &str, wall: bool) -> Self {
        match v.to_ascii_uppercase().as_str() {
            "-1" | "L" | "LEFT" => Self::Left,
            "1" | "+1" | "R" | "RIGHT" => Self::Right,
            "0" if !wall => Self::None,
            "N" | "NONE" | "NEITHER" => Self::None,
            _ => Self::Both,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Rail {
    pub joint: RailJoint,
    pub active: bool,
    pub ended: bool,
    pub model: i32,
    pub accuracy: f64,
    pub cycle: Option<(i32, usize)>,
    refreshed: bool,
}
impl Default for Rail {
    fn default() -> Self {
        Self {
            joint: RailJoint::default(),
            active: true,
            ended: false,
            model: 0,
            accuracy: 2.,
            cycle: None,
            refreshed: false,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Barrier {
    pub side: Side,
    pub model: i32,
}
#[derive(Clone, Copy, Debug)]
pub struct Pole {
    pub mode: i32,
    pub location: f64,
    pub interval: f64,
    pub model: i32,
}
impl Pole {
    /// Structures/Route/Pole.Create uses absolute block distance and
    /// accepts an error of one percent of the pole interval.
    pub fn placed_at(&self, start: TrackDistance) -> bool {
        let d = start.0 / self.interval;
        (d - (d + 0.5).floor()).abs() <= 0.01
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SupplyKind {
    Overhead,
    ThirdRail,
    FourthRail,
}
#[derive(Clone, Copy, Debug)]
pub struct Supply {
    pub dc: bool,
    pub volts: f64,
    pub amps: f64,
    pub height: f64,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Pose {
    pub offset: DVec2,
    /// Yaw, pitch and roll in radians.
    pub angles: DVec3,
}
#[derive(Debug)]
pub enum Object {
    Free {
        position: TrackDistance,
        rail: RailId,
        model: i32,
        pose: Pose,
    },
    Form {
        rail: RailId,
        other: i32,
        roof: i32,
        platform: i32,
    },
    Crack {
        rail: RailId,
        other: RailId,
        model: i32,
    },
    Signal {
        position: TrackDistance,
        model: i32,
        compatibility: bool,
        section: i32,
        pose: Pose,
        show: bool,
        post: bool,
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// A disabled range uses the host's no-fog distances.
    pub range: Option<(f64, f64)>,
    pub color: [u8; 3],
}
#[derive(Debug, Default)]
pub struct Block {
    pub geometry: TrackBlock,
    pub height: f64,
    pub ground: i32,
    pub ground_cycle: i32,
    pub weather: Option<i32>,
    pub fog: Option<Fog>,
    pub fog_defined: bool,
    pub background: Option<i32>,
    pub lighting: Lighting,
    pub rails: Map<RailId, Rail>,
    pub walls: Map<RailId, Barrier>,
    pub dikes: Map<RailId, Barrier>,
    pub poles: Map<RailId, Pole>,
    pub power: Map<(RailId, SupplyKind), Supply>,
    pub objects: Vec<Object>,
}
impl Block {
    pub(super) fn next(&self, s: &Settings) -> Self {
        let mut rails = self.rails.clone();
        for rail in rails.values_mut() {
            rail.ended = false;
            rail.refreshed = false;
            rail.joint.end = rail.joint.start;
            rail.joint.cant = 0.;
            if let Some((idx, ref mut cursor)) = rail.cycle
                && let Some(list) = s.rail_cycles.get(&idx)
                && !list.is_empty()
            {
                *cursor = (*cursor + 1) % list.len();
                rail.model = list[*cursor];
            }
        }
        Self {
            geometry: TrackBlock {
                turn: None,
                ..self.geometry
            },
            height: f64::NAN,
            ground_cycle: self.ground_cycle,
            weather: self.weather,
            fog: self.fog,
            lighting: self.lighting,
            rails,
            walls: self.walls.clone(),
            dikes: self.dikes.clone(),
            poles: self.poles.clone(),
            power: self.power.clone(),
            ..Self::default()
        }
    }
    pub(super) fn apply(
        &mut self,
        k: &str,
        c: &Command,
        s: &Settings,
        rw: bool,
    ) -> Result<bool, &'static str> {
        let id = RailId(c.int(0, 0));
        let num = |i, d| c.num(i, d);
        let len = |i, d| c.length(i, &s.units, d);
        let g = &mut self.geometry;
        match k {
            "fog" => {
                let start = num(0, 0.);
                let end = num(1, 0.);
                self.fog = Some(Fog {
                    range: (start < end).then_some((start, end)),
                    color: c.color(2, 128),
                });
                self.fog_defined = true;
            }
            "back" | "background" => self.background = Some(id.0),
            "rail" | "railstart" | "railend" | "railtype" => {
                if id.0 < 0 || id.0 == 0 && k != "railtype" {
                    return Err("invalid secondary rail");
                }
                if k == "railstart" && self.rails.get(&id).is_some_and(|r| r.active) {
                    return Err("rail already started");
                }
                if matches!(k, "railend" | "railtype")
                    && !self.rails.get(&id).is_some_and(|r| r.active)
                {
                    return Err("rail not started");
                }
                let r = self.rails.entry(id).or_default();
                if k == "railend" {
                    r.ended = true;
                    r.active = false;
                    r.refreshed = false;
                    r.joint.end = DVec2::new(len(1, r.joint.end.x), len(2, r.joint.end.y));
                } else {
                    if k != "railtype" {
                        r.ended |= r.refreshed;
                        r.refreshed = true;
                        r.active = true;
                        r.joint.start =
                            DVec2::new(len(1, r.joint.start.x), len(2, r.joint.start.y));
                        if !r.ended {
                            r.joint.end = r.joint.start;
                        }
                        r.joint.cant = num(4, 0.) * 0.001;
                    }
                    if k == "railtype" || !c.arg(3).is_empty() {
                        let model = c.int(if k == "railtype" { 1 } else { 3 }, 0);
                        r.cycle = None;
                        r.model = model;
                        if let Some(&first) = s.rail_cycles.get(&model).and_then(|v| v.first()) {
                            r.model = first;
                            r.cycle = Some((model, 0));
                        }
                    }
                }
            }
            "accuracy" | "railaccuracy" | "adhesion" | "railadhesion" => {
                let offset = usize::from(k.starts_with("rail"));
                let rail = if offset == 1 { id } else { RailId(0) };
                let r = self.rails.get_mut(&rail).ok_or("missing rail")?;
                if k.ends_with("accuracy") {
                    r.accuracy = num(offset, 2.).clamp(0., 4.);
                } else {
                    let a = num(offset, 100.);
                    r.joint.adhesion = if a < 0. { 1. } else { a * 0.01 };
                }
                if rail.0 == 0 {
                    g.accuracy = r.accuracy;
                    g.adhesion = r.joint.adhesion;
                }
            }
            "pitch" => g.pitch = num(0, 0.) * 0.001,
            "turn" => g.turn = Some(num(0, 0.)),
            "curve" => {
                g.radius = len(0, 0.);
                let cant = num(1, 0.) * 0.001;
                g.cant = match (s.signed_cant, g.radius == 0.) {
                    (true, true) => cant,
                    (false, true) => 0.,
                    (true, false) => cant * g.radius.signum(),
                    _ => cant.abs() * g.radius.signum(),
                };
            }
            "height" => self.height = len(0, 0.) + if rw { 0.3 } else { 0. },
            "ground" => self.ground_cycle = id.0,
            "rain" | "snow" => {
                if !c.arg(0).is_empty() {
                    if k == "snow" {
                        g.snow = id.0;
                    } else {
                        g.rain = id.0;
                    }
                }
                if !c.arg(1).is_empty() {
                    self.weather = Some(c.int(1, 0));
                }
            }
            "wall" | "dike" | "wallend" | "dikeend" => {
                let sides = if k.starts_with("wall") {
                    &mut self.walls
                } else {
                    &mut self.dikes
                };
                if k.ends_with("end") {
                    sides.remove(&id);
                } else {
                    sides.insert(
                        id,
                        Barrier {
                            side: Side::parse(c.arg(1), true),
                            model: c.int(2, 0),
                        },
                    );
                }
            }
            "pole" => {
                let p = self.poles.entry(id).or_insert(Pole {
                    mode: 0,
                    location: 0.,
                    interval: s.config.interval.0 * 2.,
                    model: 0,
                });
                p.mode = c.int(1, p.mode);
                p.location = num(2, p.location);
                p.interval = len(3, p.interval);
                p.model = c.int(4, p.model);
            }
            "poleend" => {
                self.poles.remove(&id);
            }
            "powersupply" | "powersupplyend" => {
                let kind = match c.arg(1).to_ascii_uppercase().as_str() {
                    "OHLE" | "1" => SupplyKind::Overhead,
                    "THIRDRAIL" | "2" => SupplyKind::ThirdRail,
                    "FOURTHRAIL" | "3" => SupplyKind::FourthRail,
                    _ => return Err("unknown power supply"),
                };
                let overhead = kind == SupplyKind::Overhead;
                if k == "powersupplyend" {
                    self.power.remove(&(id, kind));
                } else {
                    let dc = match c.arg(2).to_ascii_uppercase().as_str() {
                        "AC" | "0" => false,
                        "DC" | "1" => true,
                        _ => !overhead,
                    };
                    self.power.insert(
                        (id, kind),
                        Supply {
                            dc,
                            volts: num(3, if overhead { 25000. } else { 750. }),
                            amps: num(4, if overhead { 1000. } else { 3000. }),
                            height: num(5, if overhead { 5.3 } else { 0. }),
                        },
                    );
                }
            }
            "form" => {
                let other = match c.arg(1).to_ascii_uppercase().as_str() {
                    "L" => -1,
                    "R" => -2,
                    "9X" if rw => 9,
                    "9" if rw => -2,
                    "-9" if rw => -1,
                    _ => c.int(1, 0),
                };
                self.objects.push(Object::Form {
                    rail: id,
                    other,
                    roof: c.int(2, 0),
                    platform: c.int(3, 0),
                });
            }
            "crack" => self.objects.push(Object::Crack {
                rail: id,
                other: RailId(c.int(1, 0)),
                model: c.int(2, 0),
            }),
            "freeobj" => self.objects.push(Object::Free {
                position: TrackDistance(c.position),
                rail: id,
                model: c.int(1, 0),
                pose: c.pose(2, s),
            }),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
