//! Geometry pass from `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.cs`
//! (SmoothTurns). The subdivision policy comes from
//! `reference/OpenBVE-master/source/Plugins/Route.CsvRw/CsvRwRouteParser.ApplyRouteData.cs`.
//! The event redistribution pass belongs to route/simulation integration.
//! The reference samples just before the next joint to stay on the incoming
//! element. Its 1e-8 blend, thresholds and discrete minimization are intentional.

use super::{TrackDistance, TrackElement, TrackError};
use crate::{Orientation64, Radians64, rotate};
use glam::DVec3;

type Result<T> = std::result::Result<T, TrackError>;

fn before(a: &TrackElement, b: &TrackElement) -> TrackDistance {
    TrackDistance(0.00000001 * a.start.0 + 0.99999999 * b.start.0 - a.start.0)
}

fn estimate_radius(a: &TrackElement, b: &TrackElement) -> f64 {
    let side = a.orientation.side - b.orientation.side;
    let delta = b.position.0 - a.position.0;
    let component = |d: f64, s: f64| if s * s > 0.000001 { d / s } else { 0. };
    let x = component(delta.x, side.x);
    let z = component(delta.z, side.z);
    if x == 0. {
        z
    } else if z == 0. {
        x
    } else if x / z > 0.9 && x / z < 1.1 {
        (x * z).abs().sqrt().copysign(x)
    } else {
        0.
    }
}

fn gap(a: &TrackElement, b: &TrackElement) -> Result<DVec3> {
    Ok(b.position.0 - a.geometry_at(before(a, b))?.0.0)
}

fn shorten(a: &TrackElement, b: &mut TrackElement) -> Result<()> {
    let mut best = gap(a, b)?.length_squared();
    let step = 0.001 * (b.start.0 - a.start.0);
    let mut shift = 0.;
    for j in 1..999 {
        let trial = f64::from(j) * step;
        let point = a
            .geometry_at(TrackDistance(b.start.0 - trial - a.start.0))?
            .0;
        let error = point.0.distance_squared(b.position.0);
        if error >= best {
            break;
        }
        best = error;
        shift = trial;
    }
    b.start.0 -= shift;
    Ok(())
}

fn horizontal(v: DVec3) -> f64 {
    (v.x * v.x + v.z * v.z).sqrt()
}

fn compensate_yaw(a: &mut TrackElement, b: &mut TrackElement) -> Result<()> {
    let error = gap(a, b)?;
    let target = b.position.0 - a.position.0;
    let actual = a.geometry_at(before(a, b))?.0.0 - a.position.0;
    let (sa, sb, sc) = (horizontal(actual), horizontal(target), horizontal(error));
    let denominator = 2. * sa * sb;
    if denominator == 0. {
        return Ok(());
    }
    let angle = ((sa * sa + sb * sb - sc * sc) / denominator)
        .clamp(-1., 1.)
        .acos();
    let original = a.orientation;
    let mut choice = original;
    let mut best = f64::INFINITY;
    for yaw in [-angle, 0., angle] {
        let turn = |v| rotate(v, DVec3::Y, Radians64(yaw));
        a.orientation = Orientation64 {
            direction: turn(original.direction),
            up: turn(original.up),
            side: turn(original.side),
        };
        let d = gap(a, b)?.length_squared();
        if d < best {
            choice = a.orientation;
            best = d;
        }
    }
    a.orientation = choice;
    shorten(a, b)
}

fn smooth_joint(
    prev: &mut TrackElement,
    mid: &mut TrackElement,
    next: &mut TrackElement,
) -> Result<()> {
    let radius = estimate_radius(prev, next);
    if radius * radius <= 1. {
        return Ok(());
    }
    prev.block.radius = radius;
    mid.block.radius = radius;
    (mid.position, mid.orientation) = prev.geometry_at(before(prev, mid))?;
    shorten(mid, next)?;
    compensate_yaw(mid, next)?;
    let grade = |v: DVec3| (v.y / horizontal(v)).atan();
    let expected = next.position.0 - mid.position.0;
    let actual = mid.geometry_at(before(mid, next))?.0.0 - mid.position.0;
    let pitch = grade(actual) - grade(expected);
    if pitch * pitch > 0.00000001 {
        let frame = &mut mid.orientation;
        frame.direction = rotate(frame.direction, frame.side, Radians64(pitch));
        frame.up = rotate(frame.up, frame.side, Radians64(pitch));
    }
    Ok(())
}

pub(super) fn smooth(blocks: &[TrackElement], subdivisions: usize) -> Result<Vec<TrackElement>> {
    let last = blocks.last().ok_or(TrackError::Empty)?;
    let count = (blocks.len() - 1)
        .checked_mul(subdivisions)
        .and_then(|n| n.checked_add(1))
        .ok_or(TrackError::TooManyElements)?;
    let mut points = Vec::new();
    points
        .try_reserve_exact(count)
        .map_err(|_| TrackError::TooManyElements)?;
    for pair in blocks.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        points.push(*a);
        for j in 1..subdivisions {
            let t = j as f64 / subdivisions as f64;
            let start = TrackDistance((1. - t) * a.start.0 + t * b.start.0);
            let db = start.0 - a.start.0;
            let (position, orientation) = a.geometry_at(TrackDistance(db))?;
            points.push(TrackElement {
                start,
                position,
                orientation,
                cant: a.cant_at(b, db / (b.start.0 - a.start.0)),
                cant_tangent: 0.,
                ..*a
            });
        }
    }
    points.push(*last);
    let mut turns = Vec::new();
    for i in (subdivisions..points.len() - 1).step_by(subdivisions) {
        let (prev, mid) = (&points[i - 1], &points[i]);
        let incoming = prev.geometry_at(before(prev, mid))?.1.direction;
        let delta = mid.orientation.direction - incoming;
        if delta.x * delta.x + delta.z * delta.z > 0.0001 {
            turns.push(i);
        }
    }
    // Apply each shortening to subsequent distances once as the cursor
    // advances, avoiding a whole-route rewrite for every turn.
    let mut shift = 0.;
    let mut cursor = 0;
    for i in turns {
        for e in &mut points[cursor..=i + 1] {
            e.start.0 -= shift;
        }
        cursor = i + 2;
        if let [prev, mid, next] = &mut points[i - 1..=i + 1] {
            let start = next.start.0;
            smooth_joint(prev, mid, next)?;
            shift += start - next.start.0;
        }
    }
    for e in &mut points[cursor..] {
        e.start.0 -= shift;
    }
    Ok(points)
}
