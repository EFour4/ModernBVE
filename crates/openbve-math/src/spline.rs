//! Explicitly authored centerlines independent of CSV/RW block geometry.
//!
//! `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.TrackFollower.cs`
//! advances on straight lines and circular arcs, applying Hermite interpolation
//! to cant. `reference/OpenBVE-master/source/OpenBveApi/Routes/Track.cs`
//! smooths turns by fitting arcs. The CSV/RW parser in
//! `reference/OpenBVE-master/source/Plugins/Route.CsvRw/Namespaces/Track/Track.cs`
//! warns on CurveTransition and PitchTransition. These utilities never change
//! those legacy paths. The Hermite basis and circular limit adapt Studio's
//! `crates/bve-core/src/track.rs` (eval_cubic_slice and integrate_arc_step).

use glam::{DVec2, DVec3};
use thiserror::Error;

use crate::{Radians64, TrackDistance, WorldPos64};

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum SplineError {
    #[error("spline span must be positive and finite")]
    InvalidSpan,
    #[error("sample distance must lie within the segment")]
    OutOfBounds,
    #[error("non-finite spline input or result")]
    NonFinite,
    #[error("spline tangent has no direction at this sample")]
    Stationary,
    #[error("clothoid exceeds the integration limit, subdivide the segment")]
    ExcessiveTurn,
}

fn fraction(distance: TrackDistance, span: TrackDistance) -> Result<f64, SplineError> {
    if !span.0.is_finite() || span.0 <= 0. {
        return Err(SplineError::InvalidSpan);
    }
    if !(0.0..=span.0).contains(&distance.0) {
        return Err(SplineError::OutOfBounds);
    }
    Ok(distance.0 / span.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplineSample {
    pub position: WorldPos64,
    /// Unit tangent pointing toward increasing track distance.
    pub direction: DVec3,
}

impl SplineSample {
    fn new(point: DVec3, tangent: DVec3) -> Result<Self, SplineError> {
        if !point.is_finite() || !tangent.is_finite() {
            return Err(SplineError::NonFinite);
        }
        Ok(Self {
            position: WorldPos64(point),
            direction: tangent.try_normalize().ok_or(SplineError::Stationary)?,
        })
    }
}

/// A spatial Hermite segment. Tangents are world displacements per metre
/// of route distance. The route parameter need not equal geometric arc length.
#[derive(Clone, Copy, Debug)]
pub struct CubicSpline {
    pub start: WorldPos64,
    pub end: WorldPos64,
    pub start_tangent: DVec3,
    pub end_tangent: DVec3,
    pub span: TrackDistance,
}

impl CubicSpline {
    /// Evaluate position and analytic tangent at an offset from the start.
    pub fn sample(self, distance: TrackDistance) -> Result<SplineSample, SplineError> {
        let t = fraction(distance, self.span)?;
        let u = 1. - t;
        let delta = self.end.0 - self.start.0;
        // Anchor the displacement at the nearer knot to preserve both
        // endpoints exactly, even when their absolute magnitudes differ.
        let point = if t <= 0.5 {
            self.start.0 + delta * (t * t * (3. - 2. * t))
        } else {
            self.end.0 - delta * (u * u * (3. - 2. * u))
        } + (self.start_tangent * u - self.end_tangent * t) * (self.span.0 * t * u);
        let tangent = delta * (6. * t * u / self.span.0)
            + self.start_tangent * (u * (1. - 3. * t))
            + self.end_tangent * (t * (3. * t - 2.));
        SplineSample::new(point, tangent)
    }
}

/// Signed inverse metres, positive for right turns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curvature(pub f64);

/// A planar Euler spiral with curvature linear in horizontal arc length.
#[derive(Clone, Copy, Debug)]
pub struct Clothoid {
    pub start: WorldPos64,
    pub yaw: Radians64,
    pub start_curvature: Curvature,
    pub end_curvature: Curvature,
    pub length: TrackDistance,
}

impl Clothoid {
    /// Integrate the heading from the start. Each varying-curvature step
    /// spans at most 0.25 radians of turning, with at most 1024 steps.
    pub fn sample(self, distance: TrackDistance) -> Result<SplineSample, SplineError> {
        let t = fraction(distance, self.length)?;
        let k0 = self.start_curvature.0;
        let k1 = self.end_curvature.0;
        if !k0.is_finite() || !k1.is_finite() || !self.yaw.0.is_finite() {
            return Err(SplineError::NonFinite);
        }
        // On the unit interval the heading increment is a*u + b*u².
        let a = k0 * distance.0;
        let b = (k1 - k0) * t * distance.0 * 0.5;
        let displacement = if b == 0. {
            let half = a * 0.5;
            let sinc = if half == 0. { 1. } else { half.sin() / half };
            DVec2::from_angle(self.yaw.0 + half) * (distance.0 * sinc)
        } else {
            let steps = (4. * a.abs().max((a + 2. * b).abs())).ceil().max(1.);
            if steps > 1024. {
                return Err(SplineError::ExcessiveTurn);
            }
            let h = steps.recip();
            let mut sum = DVec2::ZERO;
            for i in 0..steps as u32 {
                let u = f64::from(i) * h;
                let yaw = self.yaw.0 + u * (a + b * u);
                let local = mean_tangent((a + 2. * b * u) * h, b * h * h);
                sum += DVec2::from_angle(yaw).rotate(local);
            }
            sum * (distance.0 * h)
        };
        // Complex components (cos, sin) correspond to native (Z, X).
        let (sin, cos) = (self.yaw.0 + a + b).sin_cos();
        SplineSample::new(
            self.start.0 + DVec3::new(displacement.y, 0., displacement.x),
            DVec3::new(sin, 0., cos),
        )
    }
}

// Integrate f(u) = exp(i*(a*u + b*u²)) from zero to one. Differentiating
// gives f' = i*(a + 2*b*u)*f, hence the coefficient recurrence below.
// |a| + |b| <= 0.5 per step, so terms beyond degree 32 are bounded by
// the exponential series tail starting at 0.5^17/17! (< 3e-20).
fn mean_tangent(a: f64, b: f64) -> DVec2 {
    let mut previous = DVec2::ZERO;
    let mut current = DVec2::X;
    let mut integral = current;
    for degree in 1..=32 {
        let n = f64::from(degree);
        let next = (current * a + previous * (2. * b)).perp() / n;
        integral += next / (n + 1.);
        previous = current;
        current = next;
    }
    integral
}
