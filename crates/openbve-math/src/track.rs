//! Integration of resolved CSV/RW blocks in native (+X right, +Y up, +Z forward) metres.
//!
//! Source map for the geometric subset:
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/CsvRwRouteParser.RouteData.cs`
//!   sets the initial heading, default block interval and rail properties.
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Namespaces/Track/Track.cs`
//!   and `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Namespaces/NonTrack/Route.cs`
//!   resolve turn ratios, pitch, radius, adhesion and gauge before integration.
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs`
//!   integrates half-angle chords and projects secondary offsets on adjacent chords.
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Structures/Route/Rail.cs`
//!   distinguishes the incoming RailEnd from the outgoing RailStart.
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector2.cs` and
//!   `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector3.cs` define
//!   Rotate, RotatePlane, GetVector3 and Cross.
//! - `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.Direction.cs`,
//!   `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.TrackElement.cs`,
//!   `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.cs` and
//!   `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.TrackFollower.cs`
//!   define the track state, tangent computation and UpdateAbsolute geometry.
//!
//! Adapted Studio's bve-core/src/track.rs boundary_step, block-start sampling
//! and partition lookup. Use the C# chord expression for partial steps too.
//! Event dispatch and vehicle state belong to the simulation, outside this query.

use crate::{
    BlockIndex, Orientation64, RailGauge, TrackDistance, WorldPos64, block_to_point_cant,
    cant_tangents, inaccuracy_at, interpolate_cant, pivot_cant,
};
use glam::{DVec2, DVec3};
use thiserror::Error;

mod turns;

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum TrackError {
    #[error("at least one block is required")]
    Empty,
    #[error("expected positive finite gauge and block length and a nonzero finite heading")]
    InvalidConfig,
    #[error("invalid geometry or rail properties at block {0:?}")]
    InvalidBlock(BlockIndex),
    #[error("track sample is outside the representable range")]
    InvalidSample,
    #[error("secondary rail span is outside the primary track")]
    RailSpan,
    #[error("turn subdivision count exceeds the available capacity")]
    TooManyElements,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i8)]
pub enum TrackDirection {
    Reverse = -1,
    #[default]
    Unknown = 0,
    Forwards = 1,
}

#[derive(Clone, Copy, Debug)]
pub struct TrackConfig {
    pub gauge: RailGauge,
    pub direction: TrackDirection,
    /// Absolute CSV/RW block number of the first resolved block.
    pub first_block: BlockIndex,
    pub interval: TrackDistance,
    /// X and Z, respectively. The first used block starts at world zero.
    pub starting_direction: DVec2,
}
impl Default for TrackConfig {
    fn default() -> Self {
        Self {
            gauge: RailGauge(1.435),
            direction: TrackDirection::Unknown,
            first_block: BlockIndex(0),
            interval: TrackDistance(25.),
            starting_direction: DVec2::Y,
        }
    }
}

/// One resolved block after command inheritance. Turn applies only once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackBlock {
    /// Signed horizontal radius in metres. Zero denotes a straight.
    pub radius: f64,
    /// Rise over horizontal run, e.g. 0.012 for 12 per mille.
    pub pitch: f64,
    /// Tangent of the instantaneous heading change. Even an explicit zero
    /// sets the parser's TurnUsed flag and enables route-wide subdivision.
    pub turn: Option<f64>,
    /// Signed cant in metres, before the block-to-point pass.
    pub cant: f64,
    pub accuracy: f64,
    pub adhesion: f64,
    pub rain: i32,
    pub snow: i32,
}

impl Default for TrackBlock {
    fn default() -> Self {
        Self {
            radius: 0.,
            pitch: 0.,
            turn: None,
            cant: 0.,
            accuracy: 2.,
            adhesion: 1.,
            rain: 0,
            snow: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RailJoint {
    /// Outgoing and incoming (lateral, vertical) offsets in metres.
    pub start: DVec2,
    pub end: DVec2,
    pub cant: f64,
    pub adhesion: f64,
}

impl Default for RailJoint {
    fn default() -> Self {
        Self {
            start: DVec2::ZERO,
            end: DVec2::ZERO,
            cant: 0.,
            adhesion: 1.,
        }
    }
}

/// Unrolled pose at an element boundary. Cant is a separate scalar profile.
#[derive(Clone, Copy, Debug)]
pub struct TrackElement {
    pub start: TrackDistance,
    pub position: WorldPos64,
    pub orientation: Orientation64,
    pub block: TrackBlock,
    pub cant: f64,
    pub cant_tangent: f64,
    rail_end: Option<WorldPos64>,
}

#[derive(Clone, Copy, Debug)]
pub struct TrackFollower {
    pub distance: TrackDistance,
    /// Index in the final element array, including any turn subdivisions.
    pub element: BlockIndex,
    pub position: WorldPos64,
    pub orientation: Orientation64,
    pub gauge: RailGauge,
    pub radius: f64,
    /// Joint value before Hermite interpolation and inaccuracy. This stateless
    /// query also populates it at exact joints, where C# retains prior state.
    pub raw_cant: f64,
    pub cant: f64,
    pub cant_due_to_inaccuracy: f64,
    pub pitch_per_mille: f64,
    pub adhesion: f64,
    pub rain: i32,
    pub snow: i32,
}

impl TrackFollower {
    /// Apply the low-rail pivot exactly once, after optional inaccuracy.
    pub fn banked_pose(&self) -> (WorldPos64, Orientation64) {
        pivot_cant(self.position, self.orientation, self.gauge, self.cant)
    }
}

// Stored before SmoothTurns, as required for CSV/RW secondary rail placement.
#[derive(Clone, Copy, Debug)]
struct Joint {
    start: TrackDistance,
    position: DVec3,
    chord: Orientation64,
}

impl Joint {
    fn offset(self, offset: DVec2) -> DVec3 {
        self.position + self.chord.side * offset.x + DVec3::Y * offset.y
    }
}

#[derive(Debug)]
pub struct Track {
    elements: Vec<TrackElement>,
    joints: Vec<Joint>,
    gauge: RailGauge,
    pub direction: TrackDirection,
}

// Positive yaw here corresponds to Vector2.Rotate(-angle) in the XZ plane.
fn planar(v: DVec3, angle: f64) -> DVec3 {
    let (sin, cos) = angle.sin_cos();
    DVec3::new(v.x * cos + v.z * sin, v.y, v.z * cos - v.x * sin)
}

fn basis(heading: DVec3, pitch: f64) -> Orientation64 {
    let direction =
        heading.with_y(pitch) * (1. / (heading.length_squared() + pitch * pitch).sqrt());
    let side = DVec3::new(heading.z, 0., -heading.x);
    Orientation64 {
        direction,
        side,
        up: direction.cross(side),
    }
}

struct Step {
    chord_direction: DVec3,
    half_angle: f64,
    delta: DVec3,
}

fn step(heading: DVec3, pitch: f64, radius: f64, distance: f64) -> Step {
    let run = distance / (1. + pitch * pitch).sqrt();
    let (half_angle, chord) = if radius == 0. {
        (0., run)
    } else {
        let b = run / radius.abs();
        let length = (2. * radius * radius * (1. - b.cos())).sqrt();
        (0.5 * radius.signum() * b, length.copysign(distance))
    };
    let chord_direction = planar(heading, half_angle);
    Step {
        chord_direction,
        half_angle,
        delta: (chord_direction * chord).with_y(run * pitch),
    }
}

impl TrackElement {
    /// Evaluate this element at a signed distance from its start, even at the
    /// far endpoint. This does not switch elements or apply cant/inaccuracy.
    pub fn geometry_at(
        &self,
        offset: TrackDistance,
    ) -> Result<(WorldPos64, Orientation64), TrackError> {
        let mut frame = self.orientation;
        let delta = if offset.0 == 0. || self.block.radius == 0. {
            frame.direction * offset.0
        } else {
            let horizontal = frame.direction.with_y(0.);
            let pitch = frame.direction.y / horizontal.length();
            let arc = step(
                horizontal
                    .try_normalize()
                    .ok_or(TrackError::InvalidSample)?,
                pitch,
                self.block.radius,
                offset.0,
            );
            frame.direction = planar(arc.chord_direction, arc.half_angle)
                .with_y(pitch)
                .try_normalize()
                .ok_or(TrackError::InvalidSample)?;
            frame.side = planar(frame.side, 2. * arc.half_angle);
            frame.up = frame.direction.cross(frame.side);
            arc.delta
        };
        let point = self.position.0 + delta;
        if !point.is_finite() {
            return Err(TrackError::InvalidSample);
        }
        Ok((WorldPos64(point), frame))
    }

    /// Linear interpolation on a secondary rail's physical chord. A terminal
    /// joint with no following rail has no chord.
    pub fn chord_point(&self, t: f64) -> Result<WorldPos64, TrackError> {
        if !(0.0..=1.).contains(&t) {
            return Err(TrackError::InvalidSample);
        }
        let end = self.rail_end.ok_or(TrackError::RailSpan)?;
        Ok(WorldPos64(self.position.0.lerp(end.0, t)))
    }

    fn cant_at(&self, next: &Self, t: f64) -> f64 {
        interpolate_cant(
            self.cant,
            next.cant,
            self.cant_tangent,
            next.cant_tangent,
            t,
        )
    }
}

fn set_tangents(elements: &mut [TrackElement], convert_blocks: bool) {
    let mut points: Vec<_> = elements.iter().map(|e| e.cant).collect();
    if convert_blocks {
        block_to_point_cant(&mut points);
    }
    let tangents = cant_tangents(&points);
    for ((e, c), m) in elements.iter_mut().zip(points).zip(tangents) {
        e.cant = c;
        e.cant_tangent = m;
    }
}

fn valid_gauge(gauge: RailGauge) -> bool {
    gauge.0.is_finite() && gauge.0 > 0.
}

impl Track {
    /// Build the primary path from resolved blocks, including turn smoothing
    /// when the CSV/RW interval permits at least two 5 m subdivisions.
    pub fn build(blocks: &[TrackBlock], config: TrackConfig) -> Result<Self, TrackError> {
        if blocks.is_empty() {
            return Err(TrackError::Empty);
        }
        let length = config.interval.0;
        if !valid_gauge(config.gauge) || !length.is_finite() || length <= 0. {
            return Err(TrackError::InvalidConfig);
        }
        let mut heading = DVec3::new(config.starting_direction.x, 0., config.starting_direction.y);
        let mut position = DVec3::ZERO;
        let mut elements = Vec::with_capacity(blocks.len());
        let mut joints = Vec::with_capacity(blocks.len());
        for (i, &block) in blocks.iter().enumerate() {
            let invalid = TrackError::InvalidBlock(BlockIndex(i));
            let number = config.first_block.0.checked_add(i).ok_or(invalid)?;
            let start = TrackDistance(number as f64 * length);
            if ![
                start.0,
                block.radius,
                block.pitch,
                block.turn.unwrap_or_default(),
                block.cant,
                block.accuracy,
                block.adhesion,
            ]
            .into_iter()
            .all(f64::is_finite)
                || block.adhesion < 0.
                || joints
                    .last()
                    .is_some_and(|prev: &Joint| prev.start >= start)
            {
                return Err(invalid);
            }
            heading = heading.try_normalize().ok_or(TrackError::InvalidConfig)?;
            let mut frame = basis(heading, block.pitch);
            if let Some(turn) = block.turn {
                let angle = turn.atan();
                heading = planar(heading, angle);
                frame.direction = planar(frame.direction, angle);
                frame.side = planar(frame.side, angle);
                frame.up = frame.direction.cross(frame.side);
            }
            let arc = step(heading, block.pitch, block.radius, length);
            if !arc.delta.is_finite() || !frame.direction.is_normalized() {
                return Err(invalid);
            }
            elements.push(TrackElement {
                start,
                position: WorldPos64(position),
                orientation: frame,
                block,
                cant: block.cant,
                cant_tangent: 0.,
                rail_end: None,
            });
            joints.push(Joint {
                start,
                position,
                chord: basis(arc.chord_direction, block.pitch),
            });
            position += arc.delta;
            if !position.is_finite() {
                return Err(invalid);
            }
            heading = planar(arc.chord_direction, arc.half_angle);
        }
        set_tangents(&mut elements, true);
        let subdivisions = (length / 5.).floor() as usize;
        if subdivisions >= 2 && blocks.iter().any(|block| block.turn.is_some()) {
            elements = turns::smooth(&elements, subdivisions)?;
            set_tangents(&mut elements, false);
        }
        Ok(Self {
            elements,
            joints,
            gauge: config.gauge,
            direction: config.direction,
        })
    }

    pub fn elements(&self) -> &[TrackElement] {
        &self.elements
    }

    /// Original block transform for rail-aligned objects, before turn smoothing.
    pub fn block_pose(
        &self,
        block: BlockIndex,
    ) -> Option<(TrackDistance, WorldPos64, Orientation64)> {
        self.joints
            .get(block.0)
            .map(|j| (j.start, WorldPos64(j.position), j.chord))
    }

    pub fn gauge(&self) -> RailGauge {
        self.gauge
    }

    /// Build one contiguous secondary rail span. The index is relative to
    /// the resolved primary blocks, before turn smoothing. Start a new span
    /// after a rail ends, so missing joints are never bridged implicitly.
    pub fn secondary_rail(
        &self,
        first: BlockIndex,
        rails: &[RailJoint],
        gauge: RailGauge,
    ) -> Result<Self, TrackError> {
        if rails.is_empty() {
            return Err(TrackError::Empty);
        }
        if !valid_gauge(gauge) {
            return Err(TrackError::InvalidConfig);
        }
        let joints = self
            .joints
            .get(first.0..)
            .and_then(|tail| tail.get(..rails.len()))
            .ok_or(TrackError::RailSpan)?;
        let mut elements = Vec::with_capacity(rails.len());
        for (i, (&joint, &rail)) in joints.iter().zip(rails).enumerate() {
            let invalid = TrackError::InvalidBlock(BlockIndex(i));
            let position = joint.offset(rail.start);
            if !position.is_finite()
                || !rail.end.is_finite()
                || !rail.cant.is_finite()
                || !rail.adhesion.is_finite()
                || rail.adhesion < 0.
            {
                return Err(invalid);
            }
            let rail_end = joints
                .get(i + 1)
                .zip(rails.get(i + 1))
                .map(|(j, r)| WorldPos64(j.offset(r.end)));
            let orientation = if let Some(end) = rail_end {
                Orientation64::from_direction_up(end.0 - position, DVec3::Y).ok_or(invalid)?
            } else {
                joint.chord
            };
            // ApplyRouteData sets cant and adhesion on otherwise zero-initialized secondary elements.
            let block = TrackBlock {
                cant: rail.cant,
                adhesion: rail.adhesion,
                accuracy: 0.,
                ..Default::default()
            };
            elements.push(TrackElement {
                start: joint.start,
                position: WorldPos64(position),
                orientation,
                block,
                cant: rail.cant,
                cant_tangent: 0.,
                rail_end,
            });
        }
        set_tangents(&mut elements, true);
        Ok(Self {
            elements,
            joints: Vec::new(),
            gauge,
            direction: TrackDirection::Unknown,
        })
    }

    /// Binary search with right-continuous joints. The first and last elements
    /// extrapolate outside the range, as in UpdateAbsolute. No mutable cursor
    /// or event history is needed for world-coordinate evaluation.
    pub fn follow(
        &self,
        distance: TrackDistance,
        add_inaccuracy: bool,
    ) -> Result<TrackFollower, TrackError> {
        if !distance.0.is_finite() {
            return Err(TrackError::InvalidSample);
        }
        let i = self
            .elements
            .partition_point(|e| e.start <= distance)
            .saturating_sub(1);
        let e = self.elements.get(i).ok_or(TrackError::Empty)?;
        let db = distance.0 - e.start.0;
        let (mut position, orientation) = e.geometry_at(TrackDistance(db))?;
        let (mut cant, end_level, t) = if let Some(next) = self.elements.get(i + 1) {
            let t = (db / (next.start.0 - e.start.0)).clamp(0., 1.);
            (e.cant_at(next, t), next.block.accuracy, t)
        } else {
            (e.cant, e.block.accuracy, 0.)
        };
        let mut cant_due_to_inaccuracy = 0.;
        if add_inaccuracy {
            let noise = inaccuracy_at(distance, self.gauge, e.block.accuracy, end_level, t);
            position.0 += orientation.side * noise.lateral + orientation.up * noise.vertical;
            cant += noise.cant;
            cant_due_to_inaccuracy = noise.cant;
        }
        if !position.0.is_finite() || !cant.is_finite() {
            return Err(TrackError::InvalidSample);
        }
        Ok(TrackFollower {
            distance,
            element: BlockIndex(i),
            position,
            orientation,
            gauge: self.gauge,
            radius: e.block.radius,
            raw_cant: e.cant,
            cant,
            cant_due_to_inaccuracy,
            pitch_per_mille: e.block.pitch * 1000.,
            adhesion: e.block.adhesion,
            rain: e.block.rain,
            snow: e.block.snow,
        })
    }
}
