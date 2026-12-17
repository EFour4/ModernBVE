//! Superelevation, track irregularity and the separate gauge-pivot transform.
//!
//! Source map for the read-only C# snapshot:
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Namespaces/NonTrack/Options.cs`
//!   and `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Namespaces/Track/Track.cs`
//!   define the two `Track.Curve` sign conventions. `Track.Rail` uses raw signed mm.
//! - `reference/OpenBVE-master/source/Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs`
//!   converts block values to joint values in reverse order.
//! - `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.cs` computes the
//!   cant tangents and the three deterministic inaccuracy signals.
//! - `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.TrackFollower.cs`
//!   interpolates cant and inaccuracy independently, leaving the basis unrolled.
//! - `reference/OpenBVE-master/source/TrainManager/Car/CarBase.cs`
//!   (`UpdateTopplingCantAndSpring`) supplies the roll spring, axle cant mean
//!   and pivot. Track geometry never accumulates these vehicle displacements.
//!
//! Adapted the sign handling and banked basis from Studio's
//! `crates/bve-core/src/alignment.rs` and `crates/bve-core/src/track.rs`.
//! The CSV/RW tangent limiter and gauge offsets follow the C# runtime.

use std::time::Duration;

use crate::{Orientation64, Radians64, RailGauge, TrackDistance, WorldPos64, rotate};

/// `Options.CantBehavior` for the primary rail.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CantBehavior {
    #[default]
    Unsigned,
    Signed,
}

// System.Math.Sign(0.0) is zero, while f64::signum distinguishes ±0.
fn sign(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value.signum() }
}

/// Convert authored millimetres to signed metres. Positive cant lowers the right rail.
#[must_use]
pub fn effective_cant(radius: f64, cant_mm: f64, behavior: CantBehavior) -> f64 {
    let metres = cant_mm * 0.001;
    match behavior {
        CantBehavior::Unsigned => metres.abs() * sign(radius),
        CantBehavior::Signed if radius == 0.0 => metres,
        CantBehavior::Signed => metres * sign(radius),
    }
}

/// Replace each block's cant in metres with the cant at its starting joint.
/// Descending iteration preserves the previous block's authored value.
pub fn block_to_point_cant(cants: &mut [f64]) {
    for j in (1..cants.len()).rev() {
        let previous = cants[j - 1];
        let current = cants[j];
        if current == 0.0 {
            cants[j] = previous;
        } else if previous != 0.0 {
            if sign(previous) != sign(current) {
                cants[j] = 0.5 * (current + previous);
            } else if previous.abs() > current.abs() {
                cants[j] = previous;
            }
        }
    }
}

/// Limited Hermite tangents in metres per normalized interval. Endpoint
/// tangents start as one-sided differences. The limiter mutates shared
/// endpoints in order, which matters for consecutive steep changes.
#[must_use]
pub fn cant_tangents(cants: &[f64]) -> Vec<f64> {
    let mut tangents = vec![0.0; cants.len()];
    if cants.len() < 2 {
        return tangents;
    }
    let last = cants.len() - 1;
    tangents[0] = cants[1] - cants[0];
    tangents[last] = cants[last] - cants[last - 1];
    for (i, w) in cants.windows(3).enumerate() {
        tangents[i + 1] = 0.5 * ((w[1] - w[0]) + (w[2] - w[1]));
    }
    for (i, w) in cants.windows(2).enumerate() {
        let delta = w[1] - w[0];
        if delta == 0.0 {
            tangents[i] = 0.0;
            tangents[i + 1] = 0.0;
        } else {
            let a = tangents[i] / delta;
            let b = tangents[i + 1] / delta;
            let norm_sq = a * a + b * b;
            if norm_sq > 9.0 {
                let scale = 3.0 / norm_sq.sqrt();
                tangents[i] = scale * a * delta;
                tangents[i + 1] = scale * b * delta;
            }
        }
    }
    tangents
}

/// Evaluate signed cant at the given fraction of the current track interval.
#[must_use]
pub fn interpolate_cant(start: f64, end: f64, start_tangent: f64, end_tangent: f64, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * start
        + (t3 - 2.0 * t2 + t) * start_tangent
        + (-2.0 * t3 + 3.0 * t2) * end
        + (t3 - t2) * end_tangent
}

/// Additive displacement along the unrolled side and up axes, plus cant, all in metres.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct TrackInaccuracy {
    pub lateral: f64,
    pub vertical: f64,
    pub cant: f64,
}

fn irregularity(position: TrackDistance, gauge: RailGauge, level: f64) -> TrackInaccuracy {
    if level <= 0.0 {
        return TrackInaccuracy::default();
    }
    let z = (0.25 * level).powf(1.2) * position.0;
    let lateral = 0.14 * (0.5843 * z).sin() + 0.82 * (0.2246 * z).sin() + 0.55 * (0.1974 * z).sin();
    let vertical =
        0.18 * (0.5172 * z).sin() + 0.37 * (0.3251 * z).sin() + 0.91 * (0.3773 * z).sin();
    let cant = 0.23 * (0.3131 * z).sin() + 0.54 * (0.5807 * z).sin() + 0.81 * (0.3621 * z).sin();
    TrackInaccuracy {
        lateral: lateral * (0.0035 * gauge.0 * level),
        vertical: vertical * (0.0020 * gauge.0 * level),
        cant: cant * (0.0025 * gauge.0 * level),
    }
}

/// Compute both endpoint signals at the same absolute position and blend
/// their displacements. Interpolating the accuracy level would change phase.
#[must_use]
pub fn inaccuracy_at(
    position: TrackDistance,
    gauge: RailGauge,
    start_level: f64,
    end_level: f64,
    t: f64,
) -> TrackInaccuracy {
    let a = irregularity(position, gauge, start_level);
    let t = t.clamp(0.0, 1.0);
    if start_level == end_level || t == 0.0 {
        return a;
    }
    let b = irregularity(position, gauge, end_level);
    TrackInaccuracy {
        lateral: (1.0 - t) * a.lateral + t * b.lateral,
        vertical: (1.0 - t) * a.vertical + t * b.vertical,
        cant: (1.0 - t) * a.cant + t * b.cant,
    }
}

/// Shaking component of the roll angle. The simulator owns one state per
/// vehicle and advances it at simulation ticks, never during track lookup.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct CantSpring {
    pub angle: Radians64,
    pub shake_direction: f64,
    /// Radians per second.
    pub angular_speed: f64,
}

impl CantSpring {
    /// Advance the roll spring by one tick using the pre-decay target angle.
    pub fn step(&mut self, elapsed: Duration, derailed: bool) {
        let dt = elapsed.as_secs_f64();
        let shake = self.shake_direction;
        let target = 0.15 * (0.03 * shake).atan();
        let decay = (0.5 + shake * shake) * dt;
        self.shake_direction = sign(shake) * (shake.abs() - decay).max(0.0);
        let error = target - self.angle.0;
        let acceleration = if derailed { 15.0 } else { 1.5 * error.abs() };
        self.angular_speed += sign(error) * acceleration * dt;
        let damping = 0.25 * acceleration * dt;
        self.angular_speed =
            sign(self.angular_speed) * (self.angular_speed.abs() - damping).max(0.0);
        self.angle.0 += self.angular_speed * dt;
    }
}

/// Roll a single track sample about the low rail of a positive-width gauge.
/// The returned frame is independent of the unrolled track centreline.
#[must_use]
pub fn pivot_cant(
    position: WorldPos64,
    orientation: Orientation64,
    gauge: RailGauge,
    cant: f64,
) -> (WorldPos64, Orientation64) {
    pivot_axles(position, orientation, gauge, cant, cant, Radians64(0.0))
}

/// Apply the same low-rail pivot to any point on an unrolled vehicle frame.
/// Both axles share the basis and the angular mean of their cants in metres.
/// A positive gauge is required. Toppling and acceleration pitch are separate.
#[must_use]
pub fn pivot_axles(
    position: WorldPos64,
    orientation: Orientation64,
    gauge: RailGauge,
    front_cant: f64,
    rear_cant: f64,
    shaking_angle: Radians64,
) -> (WorldPos64, Orientation64) {
    let mean = 0.5 * (front_cant.atan() + rear_cant.atan());
    let angle = (mean.tan() / gauge.0).atan() + shaking_angle.0;
    let (sin, cos) = angle.sin_cos();
    let cx = sign(angle) * 0.5 * gauge.0 * (1.0 - cos);
    let cy = (0.5 * gauge.0 * sin).abs();
    let offset = orientation.side * cx + orientation.up * cy;
    let direction = orientation.direction;
    let roll = Radians64(-angle);
    let basis = Orientation64 {
        direction,
        side: rotate(orientation.side, direction, roll),
        up: rotate(orientation.up, direction, roll),
    };
    (WorldPos64(position.0 + offset), basis)
}
