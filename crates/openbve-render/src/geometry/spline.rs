//! Repetition over authored Hermite segments. The caller resolves route
//! lifetimes, pole intervals, mirror variants and offsets before batching.
//! Frames adapt Studio bve-mesh-ops/src/loft.rs (LICENSE-Studio-MIT) using the
//! simulator's side and up from CsvRwRouteParser.ApplyRouteData.cs 785-788.

use super::GeometryError;
use glam::{DVec3, Mat4, Vec2};
use openbve_math::{CubicSpline, FloatingOrigin, Orientation64, TrackDistance, WorldPos64};
use openbve_rhi::{BufferKind, CommandEncoder, Device, Shader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatKind {
    Rail,
    Sleeper,
    Ballast,
    Pole,
    Catenary,
}

#[derive(Clone, Copy, Debug)]
pub struct SplineRun {
    pub path: CubicSpline,
    pub kind: RepeatKind,
    /// Local side and up offsets, in metres.
    pub offset: Vec2,
    pub first: TrackDistance,
    /// Rail, ballast and wire prototypes extend from z=0 to this length.
    /// Sleepers and poles are rigid objects anchored at z=0.
    pub spacing: TrackDistance,
    pub count: u32,
}

impl SplineRun {
    fn continuous(&self) -> bool {
        matches!(
            self.kind,
            RepeatKind::Rail | RepeatKind::Ballast | RepeatKind::Catenary
        )
    }

    fn validate(&self, origin: FloatingOrigin) -> Result<(), GeometryError> {
        let step = self.spacing.0;
        if self.count == 0 || step <= 0. || !step.is_finite() || !self.offset.is_finite() {
            return Err(GeometryError::InvalidRun);
        }
        if self.count > MAX_INSTANCES {
            return Err(GeometryError::Capacity);
        }
        let last = self.count - u32::from(!self.continuous());
        self.path.sample(self.first)?;
        self.path
            .sample(TrackDistance(self.first.0 + last as f64 * step))?;
        if !origin.relative(self.path.start).0.is_finite()
            || !origin.relative(self.path.end).0.is_finite()
            || !(step as f32).is_finite()
            || step as f32 <= 0.
            || !((step / self.path.span.0) as f32).is_finite()
            || (step / self.path.span.0) as f32 <= 0.
        {
            return Err(GeometryError::InvalidRun);
        }
        Ok(())
    }

    fn frame(&self, i: u32) -> Result<(WorldPos64, Orientation64), GeometryError> {
        let s = self
            .path
            .sample(TrackDistance(self.first.0 + i as f64 * self.spacing.0))?;
        let frame = Orientation64::from_direction_up(s.direction, DVec3::Y)
            .ok_or(GeometryError::InvalidRun)?;
        let p = s.position.0 + frame.side * self.offset.x as f64 + frame.up * self.offset.y as f64;
        Ok((WorldPos64(p), frame))
    }

    /// CPU equivalent for bounds queries. Continuous runs share endpoints
    /// even on curves with a lateral offset. Only the longitudinal axis scales.
    pub fn transforms(&self, origin: FloatingOrigin) -> Result<Vec<Mat4>, GeometryError> {
        self.validate(origin)?;
        let mut result = Vec::with_capacity(self.count as usize);
        for i in 0..self.count {
            let (p, mut frame) = self.frame(i)?;
            if self.continuous() {
                let (next, _) = self.frame(i + 1)?;
                let chord = next.0 - p.0;
                frame = Orientation64::from_direction_up(chord, DVec3::Y)
                    .ok_or(GeometryError::InvalidRun)?;
                frame.direction = chord / self.spacing.0;
            }
            let matrix = origin.model_matrix(p, frame);
            if !matrix.is_finite() {
                return Err(GeometryError::InvalidRun);
            }
            result.push(matrix);
        }
        Ok(result)
    }
}

const MAX_INSTANCES: u32 = 64 * 65535;
const DESCRIPTOR_WORDS: usize = 18;
const MATRIX_WORDS: usize = 16;

pub struct SplinePipeline<D: Device> {
    pipeline: D::Pipeline,
}

impl<D: Device> SplinePipeline<D> {
    pub fn new(device: &D) -> Result<Self, GeometryError> {
        Ok(Self {
            pipeline: device
                .create_compute_pipeline(Shader::new(include_str!("spline.wgsl"), "place"))?,
        })
    }

    /// Writes one column-major mat4 (16 words) per instance, in run order.
    /// The trailing descriptors are private. Only the prefix needs copying
    /// when assembling a frame. Degenerate GPU frames produce a zero matrix.
    pub fn dispatch(
        &self,
        device: &D,
        encoder: &mut D::Encoder,
        origin: FloatingOrigin,
        runs: &[SplineRun],
    ) -> Result<D::Buffer, GeometryError> {
        if runs.is_empty() {
            return Err(GeometryError::InvalidRun);
        }
        let mut count = 0u32;
        for run in runs {
            run.validate(origin)?;
            count = count
                .checked_add(run.count)
                .filter(|&n| n <= MAX_INSTANCES)
                .ok_or(GeometryError::Capacity)?;
        }
        let mut words = vec![0; count as usize * MATRIX_WORDS];
        words.reserve(runs.len() * DESCRIPTOR_WORDS + 1);
        let mut start = 0;
        for run in runs {
            let path = run.path;
            let span = path.span.0;
            words.push(start);
            for vector in [
                origin.relative(path.start).0,
                (path.end.0 - path.start.0).as_vec3(),
                (path.start_tangent * span).as_vec3(),
                (path.end_tangent * span).as_vec3(),
            ] {
                if !vector.is_finite() {
                    return Err(GeometryError::InvalidRun);
                }
                words.extend(vector.to_array().map(f32::to_bits));
            }
            words.extend(run.offset.to_array().map(f32::to_bits));
            words.push(((run.first.0 / span) as f32).to_bits());
            words.push(((run.spacing.0 / span) as f32).to_bits());
            words.push(if run.continuous() {
                (run.spacing.0 as f32).to_bits()
            } else {
                0
            });
            start += run.count;
        }
        words.push(runs.len() as u32);
        let storage = device.create_buffer(BufferKind::Storage, &words)?;
        encoder.dispatch(&self.pipeline, &storage, [count.div_ceil(64), 1, 1])?;
        Ok(storage)
    }
}
