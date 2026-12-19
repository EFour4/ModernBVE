//! CSV/RW runtime route data. See Plugins/Route.CsvRw/CsvRwRouteParser.cs,
//! .RouteData.cs and .ApplyRouteData.cs. Adapted Studio bve-core's indexed
//! route representation (LICENSE-Studio-MIT), retaining source commands
//! alongside resolved blocks. Positions are metres, angles radians, times
//! seconds from midnight, velocities metres/second. Assets stay as virtual
//! paths until a host loads them.
mod blocks;
mod events;
pub mod preprocess;
mod settings;
mod stations;
mod xml;
pub use blocks::*;
pub use events::*;
pub use preprocess::*;
pub use settings::*;
pub use stations::*;
pub use xml::*;

use crate::{
    DiagnosticWarning, FormatError,
    encoding::{TextEncoding, read_text},
    numeric::number,
    script::ScriptRandom,
};
use glam::{DVec2, DVec3};
use openbve_math::{
    BlockIndex, RailGauge, RailJoint, Track, TrackBlock, TrackConfig, TrackDirection,
    TrackDistance, TrackError,
};
use std::{collections::BTreeMap as Map, path::Path};

#[derive(Debug)]
pub struct Route {
    pub settings: Settings,
    /// Block zero in this vector corresponds to config.first_block.
    pub blocks: Vec<Block>,
    fog_keys: Vec<(TrackDistance, Fog)>,
    pub track: Track,
    pub secondary: Map<RailId, Vec<Track>>,
    pub stations: Vec<Station>,
    pub sections: Vec<Section>,
    pub points: Vec<Point>,
    pub markers: Vec<Marker>,
    pub events: Vec<PlacedEvent>,
    pub commands: Vec<Command>,
    pub warnings: Vec<DiagnosticWarning>,
}
// CsvRwRouteParser.ApplyRouteData. Store explicit changes once, including
// the flat part before a legacy ramp. Seeking then needs no event replay.
fn fog_keys(settings: &Settings, blocks: &[Block]) -> Vec<(TrackDistance, Fog)> {
    let mut keys = Vec::new();
    let step = settings.config.interval.0;
    let mut previous = Fog {
        range: None,
        color: [128; 3],
    };
    for (i, block) in blocks.iter().enumerate().filter(|(_, b)| b.fog_defined) {
        let Some(fog) = block.fog else { continue };
        let start = (settings.config.first_block.0 + i) as f64 * step;
        if start == 0. || settings.fog_transition {
            if start > 0. && keys.is_empty() {
                keys.push((TrackDistance(-step), previous));
            }
            keys.push((TrackDistance(start), fog));
        } else {
            if keys.last().is_none_or(|(at, _)| at.0 < start) {
                keys.push((TrackDistance(start), previous));
            }
            keys.push((TrackDistance(start + step), fog));
        }
        previous = fog;
    }
    keys
}

impl Route {
    /// NewRenderer.cs interpolates distance and RGB bytes in single precision.
    pub fn fog_at(&self, camera: TrackDistance, viewing_distance: f64) -> Option<Fog> {
        let keys = &self.fog_keys;
        let i = keys.partition_point(|(at, _)| at.0 <= camera.0);
        let &(a, from) = keys.get(i.saturating_sub(1))?;
        let &(b, to) = keys.get(i).unwrap_or(&(a, from));
        let t = if b.0 > a.0 {
            ((camera.0 - a.0) / (b.0 - a.0)) as f32
        } else {
            0.
        };
        let mix = |x: f32, y: f32| x * (1. - t) + y * t;
        let clear = (viewing_distance * 4. / 3.).max(800.);
        let range = |fog: Fog| fog.range.unwrap_or((clear, clear * 2.));
        let (x, y) = range(from);
        let (u, v) = range(to);
        let start = f64::from(mix(x as f32, u as f32));
        let end = f64::from(mix(y as f32, v as f32));
        (start < end && start < viewing_distance).then(|| Fog {
            range: Some((start, end)),
            color: std::array::from_fn(|i| {
                mix(f32::from(from.color[i]), f32::from(to.color[i])) as u8
            }),
        })
    }

    /// Route.CsvRw/CsvRwRouteParser.PreprocessOptions.cs overrides the
    /// user's compatibility setting only when the route supplies a mode.
    pub fn legacy_object_lighting(&self, default: bool) -> bool {
        if self.commands.iter().any(|c| {
            matches!(
                c.name.as_str(),
                "options.enablebvetshacks" | "options.enablehacks"
            ) && !c.args.is_empty()
        }) {
            self.settings.hacks
        } else {
            default
        }
    }
}

impl Command {
    fn arg(&self, i: usize) -> &str {
        self.args.get(i).map_or("", String::as_str)
    }
    fn num(&self, i: usize, d: f64) -> f64 {
        number(self.arg(i)).unwrap_or(d)
    }
    fn int(&self, i: usize, d: i32) -> i32 {
        let v = self.num(i, d.into()).round_ties_even();
        if v < i32::MIN as f64 || v > i32::MAX as f64 {
            d
        } else {
            v as i32
        }
    }
    fn length(&self, i: usize, units: &[f64], d: f64) -> f64 {
        parse_length(self.arg(i), units).unwrap_or(d)
    }
    fn pose(&self, i: usize, s: &Settings) -> Pose {
        let angle = |i| self.num(i, 0.).to_radians();
        Pose {
            offset: DVec2::new(
                self.length(i, &s.units, 0.),
                self.length(i + 1, &s.units, 0.),
            ),
            angles: DVec3::new(angle(i + 2), angle(i + 3), angle(i + 4)),
        }
    }
    fn color(&self, i: usize, default: u8) -> [u8; 3] {
        std::array::from_fn(|j| {
            self.int(i + j, default.into())
                .try_into()
                .unwrap_or(default)
        })
    }
    fn warning(&self, msg: &str) -> DiagnosticWarning {
        DiagnosticWarning {
            path: self.path.clone(),
            line: self.line,
            column: self.column,
            message: format!("{}: {msg}", self.name),
        }
    }
}
// CsvRwRouteParser.Functions.TryParseTime accepts H.MMSS and H:MMSS,
// including three trailing digits (two minutes digits, one seconds digit).
fn time(raw: &str) -> Option<f64> {
    let value = raw.split_whitespace().collect::<String>();
    let (h, t) = value.split_once(['.', ':']).unwrap_or((&value, "00"));
    let h = h.parse::<i32>().ok()?;
    let t = t.get(..t.len().min(4))?;
    let (m, s) = if t.len() > 2 {
        (t.get(..2)?, t.get(2..)?)
    } else {
        (t, "0")
    };
    Some(3600. * h as f64 + 60. * m.parse::<u32>().ok()? as f64 + s.parse::<u32>().ok()? as f64)
}
pub fn read_route(
    path: &Path,
    encoding: Option<TextEncoding>,
    seed: i32,
) -> Result<Route, FormatError> {
    parse_route(path, &read_text(path, encoding)?.text, seed)
}
pub fn parse_route(path: &Path, text: &str, seed: i32) -> Result<Route, FormatError> {
    parse_with_objects(
        path,
        text,
        path.parent().unwrap_or(Path::new(".")),
        &mut ScriptRandom::seeded(seed),
    )
}
fn geometry_error(e: TrackError) -> FormatError {
    FormatError::Invalid(format!("route geometry: {e}"))
}
/// Supply the Railway/Object directory for marker scripts and share the
/// host random stream with station defaults and simulation scripts.
pub fn parse_with_objects(
    path: &Path,
    text: &str,
    objects: &Path,
    random: &mut ScriptRandom,
) -> Result<Route, FormatError> {
    let source = preprocess_with_random(path, text, random)?;
    let mut runtime = events::Runtime {
        warnings: source.warnings,
        ..Default::default()
    };
    let root = path.parent().unwrap_or(Path::new("."));
    let mut settings = Settings::read(
        &source.commands,
        source.unit_of_length,
        root,
        objects,
        &mut runtime.warnings,
    );
    let interval = settings.config.interval.0;
    let invalid = |msg: &str| FormatError::parse(path, 1, 1, msg);
    if !interval.is_finite() || interval <= 0. {
        return Err(invalid("invalid block length"));
    }
    let block = |p: f64| (p / interval + 0.001).floor() as usize;
    let first = block(
        source
            .first_position
            .ok_or_else(|| invalid("no track positions"))?,
    );
    let last = source.last_position.unwrap_or(0.);
    let final_block = block(last);
    let end = block(last + 600.)
        .checked_add(1)
        .ok_or_else(|| invalid("track position overflow"))?;
    let count = end.saturating_sub(first).saturating_add(1);
    let turns = source.commands.iter().any(|c| c.name == "track.turn");
    if count > 500_000 || turns && count.saturating_mul((interval / 5.) as usize) > 2_000_000 {
        return Err(invalid("route exceeds geometry capacity"));
    }
    settings.config.first_block = BlockIndex(first);
    let mut ctx = events::Context {
        settings: &settings,
        rw: source.is_rw,
        root,
        objects,
        random,
    };
    let mut blocks = Vec::with_capacity(count);
    let mut cmds = source
        .commands
        .iter()
        .filter(|c| c.name.starts_with("track."))
        .peekable();
    let mut previous_height = 0;
    let mut sounds = (0, 0);
    let mut rain = 0;
    let mut entries = 0;
    for index in first..=end {
        let mut b = if let Some(prev) = blocks.last() {
            Block::next(prev, &settings)
        } else {
            Block {
                rails: Map::from([(RailId(0), Rail::default())]),
                height: if source.is_rw { 0.3 } else { 0. },
                lighting: settings.lighting,
                ..Block::default()
            }
        };
        let base = index as f64 * interval;
        while let Some(c) = cmds.next_if(|c| block(c.position) <= index) {
            runtime.command(c, &mut b, base, &mut ctx)?;
        }
        entries += b.rails.len() + b.walls.len() + b.dikes.len() + b.poles.len() + b.power.len();
        if entries > 2_000_000 {
            return Err(invalid("too many inherited rail records"));
        }
        if index == final_block && b.geometry.radius.abs() < 300. {
            b.geometry.radius = 0.;
        }
        if b.height.is_finite() {
            let span = blocks.len() - previous_height;
            if span > 1 {
                let start = blocks[previous_height].height;
                let step = (b.height - start) / span as f64;
                let mut h = start;
                for prev in &mut blocks[previous_height + 1..] {
                    h += step;
                    prev.height = h;
                }
            }
            previous_height = blocks.len();
        }
        b.ground = settings
            .ground_cycles
            .get(&b.ground_cycle)
            .filter(|v| !v.is_empty())
            .map_or(b.ground_cycle, |v| v[index % v.len()]);
        if let Some(id) = b.background {
            runtime
                .events
                .push(PlacedEvent::new(base, Event::Background(id)));
        }
        // Legacy fog reaches the block's value at its far end. In
        // transition mode only explicit keyframes are emitted, at the start.
        let emit_fog = if settings.fog_transition {
            b.fog_defined
        } else {
            index != 0
        };
        if emit_fog {
            let target = TrackDistance(if settings.fog_transition {
                base
            } else {
                base + interval
            });
            runtime
                .events
                .push(PlacedEvent::new(base, Event::Fog { target, fog: b.fog }));
        }
        if b.geometry.rain != rain {
            rain = b.geometry.rain;
            runtime
                .events
                .push(PlacedEvent::new(base, events::rain(rain)));
        }
        let model = b.rails[&RailId(0)].model;
        let run = settings.run.get(&model).copied().unwrap_or(0);
        let flange = settings.flange.get(&model).copied().unwrap_or(0);
        if sounds != (run, flange) {
            runtime
                .events
                .push(PlacedEvent::new(base, Event::RailSounds { run, flange }));
            sounds = (run, flange);
        }
        blocks.push(b);
    }
    let h = blocks[previous_height].height;
    for b in &mut blocks[previous_height + 1..] {
        b.height = h;
    }
    let geometry: Vec<_> = blocks.iter().map(|b| b.geometry).collect();
    let track = Track::build(&geometry, settings.config).map_err(geometry_error)?;
    let secondary = secondary_tracks(&blocks, &track)?;
    for point in &mut runtime.points {
        point.resolve(&blocks, settings.config);
    }
    let fog_keys = fog_keys(&settings, &blocks);
    let mut route = Route {
        fog_keys,
        settings,
        track,
        secondary,
        blocks,
        commands: source.commands,
        stations: runtime.stations,
        sections: runtime.sections,
        points: runtime.points,
        markers: runtime.markers,
        events: runtime.events,
        warnings: runtime.warnings,
    };
    route.stations_finish();
    route.distribute();
    Ok(route)
}
// Close each rail at its incoming offset. A simultaneous restart owns a
// separate outgoing joint even when the same rail index is reused.
fn secondary_tracks(
    blocks: &[Block],
    track: &Track,
) -> Result<Map<RailId, Vec<Track>>, FormatError> {
    let mut open = Map::<RailId, (usize, Vec<RailJoint>)>::new();
    let mut result = Map::<RailId, Vec<Track>>::new();
    let mut finish = |id, start, joints: &[RailJoint]| -> Result<(), FormatError> {
        let span = track
            .secondary_rail(BlockIndex(start), joints, track.gauge())
            .map_err(geometry_error)?;
        result.entry(id).or_default().push(span);
        Ok(())
    };
    for (i, b) in blocks.iter().enumerate() {
        for (&id, r) in &b.rails {
            if id.0 <= 0 {
                continue;
            }
            if r.ended
                && let Some((start, mut joints)) = open.remove(&id)
            {
                joints.push(RailJoint {
                    start: r.joint.end,
                    ..r.joint
                });
                finish(id, start, &joints)?;
            }
            if r.active {
                open.entry(id)
                    .or_insert_with(|| (i, Vec::new()))
                    .1
                    .push(r.joint);
            }
        }
    }
    for (id, (start, joints)) in open {
        finish(id, start, &joints)?;
    }
    Ok(result)
}
