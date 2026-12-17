//! Two-phase compute visibility for camera-relative, reverse-Z rendering.
//!
//! Adapted from Studio bve-editor/src/culling.rs (LICENSE-Studio-MIT):
//! reject only when the entire box lies outside a plane. Projecting its
//! eight corners also yields conservative screen bounds for Hi-Z. See
//! LibRender2/Shadows/FrustumUtils.cs for the homogeneous convention and
//! BaseRenderer.cs:468–469 for inclusive depth. Our clip Z is in [0,w].
//!
//! 1. Supply last frame's opaque depth (zero on history reset).
//! 2. [Culler::early] tests the current frustum, then predicts occlusion
//!    using the **previous** transforms and depth.
//! 3. Draw the early list, writing the current opaque depth. With multiple
//!    samples, supply the minimum including clear samples for each pixel.
//! 4. [Culler::late] rebuilds Hi-Z and retests deferred draws against
//!    **current** transforms and depth. Draw the survivors once.

use glam::Mat4;
use openbve_math::Aabb32;
use openbve_rhi::{Buffer, CommandEncoder, Device, IndexedIndirect, Result, RhiError, Shader};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug)]
pub struct Candidate {
    /// Bounds of every instance covered by this draw in each frame's
    /// floating origin. Include deformation and all selected LODs.
    pub current: Aabb32,
    pub previous: Aabb32,
    pub draw: IndexedIndirect,
}

/// Absolute word offsets in a shared RHI storage buffer. Draw arrays
/// contain one five-word indexed indirect record per input in input order.
/// Skipped records have zero instances. Depth is top-left row-major f32.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub previous_depth: u32,
    pub current_depth: u32,
    pub early_draws: u32,
    pub late_draws: u32,
    extent: [u32; 2],
    count: u32,
    pub(crate) words: u32,
}

const HEADER: u32 = 48;
const CANDIDATE: u32 = 2 * 6 + IndexedIndirect::WORDS as u32;
const GROUP: u32 = 64;

fn half(extent: [u32; 2]) -> [u32; 2] {
    extent.map(|x| x.div_ceil(2))
}

/// Pack camera transforms, candidates, zeroed outputs, depth and one
/// reusable Hi-Z pyramid. The caller can append additional frame data at
/// the word offset stored in word zero. Use the exact jittered matrices
/// that produced the depth images.
pub fn prepare(
    candidates: &[Candidate],
    current: Mat4,
    previous: Mat4,
    extent: [u32; 2],
) -> Result<(Vec<u32>, Layout)> {
    let (mut data, layout) = header(candidates, current, previous, extent, Vec::new())?;
    data.try_reserve_exact(layout.words as usize - data.len())
        .map_err(|_| RhiError::Invalid("visibility buffer allocation failed"))?;
    data.resize(layout.words as usize, 0);
    Ok((data, layout))
}

/// Only the changing inputs need uploading when reusing frame storage.
pub(crate) fn header(
    candidates: &[Candidate],
    current: Mat4,
    previous: Mat4,
    extent: [u32; 2],
    mut data: Vec<u32>,
) -> Result<(Vec<u32>, Layout)> {
    if !current.is_finite() || !previous.is_finite() {
        return Err(RhiError::Invalid("non-finite visibility transform"));
    }
    if candidates.len() > (65535 * GROUP) as usize
        || extent.iter().any(|x| !(1..=16384).contains(x))
    {
        return Err(RhiError::Invalid("visibility dispatch limits exceeded"));
    }
    let count = candidates.len() as u32;
    let [width, height] = extent;
    let early_draws = HEADER + count * CANDIDATE;
    let late_draws = early_draws + count * 5;
    let previous_depth = late_draws + count * 5;
    let current_depth = previous_depth + width * height;
    let pyramid = current_depth + width * height;
    let mut words = pyramid;
    let mut level = extent;
    while level != [1, 1] {
        level = half(level);
        words += level[0] * level[1];
    }
    let layout = Layout {
        previous_depth,
        current_depth,
        early_draws,
        late_draws,
        extent,
        count,
        words,
    };
    data.clear();
    data.try_reserve_exact(early_draws as usize)
        .map_err(|_| RhiError::Invalid("visibility buffer allocation failed"))?;
    data.extend([
        words,
        width,
        height,
        count,
        previous_depth,
        current_depth,
        early_draws,
        late_draws,
        pyramid,
    ]);
    // Words 9..16 are reserved for the reduction cursor.
    data.resize(16, 0);
    data.extend(current.to_cols_array().map(f32::to_bits));
    data.extend(previous.to_cols_array().map(f32::to_bits));
    for candidate in candidates {
        for bounds in [candidate.current, candidate.previous] {
            if !(bounds.min.is_finite()
                && bounds.max.is_finite()
                && bounds.min.cmple(bounds.max).all())
            {
                return Err(RhiError::Invalid("invalid visibility bounds"));
            }
            data.extend(bounds.min.to_array().map(f32::to_bits));
            data.extend(bounds.max.to_array().map(f32::to_bits));
        }
        data.extend(candidate.draw.words());
    }
    Ok((data, layout))
}

const WGSL: &str = include_str!("visibility.wgsl");

/// Compiled once per device, independent of the viewport size.
pub struct Culler<D: Device> {
    begin_early: D::Pipeline,
    begin_late: D::Pipeline,
    reduce: D::Pipeline,
    advance: D::Pipeline,
    cull: D::Pipeline,
}

impl<D: Device> Culler<D> {
    pub fn new(device: &D) -> Result<Self> {
        let compile = |entry| device.create_compute_pipeline(Shader::new(WGSL, entry));
        Ok(Self {
            begin_early: compile("begin_early")?,
            begin_late: compile("begin_late")?,
            reduce: compile("reduce")?,
            advance: compile("advance")?,
            cull: compile("cull")?,
        })
    }

    pub fn early(
        &self,
        encoder: &mut D::Encoder,
        storage: &D::Buffer,
        layout: &Layout,
    ) -> Result<()> {
        self.encode(encoder, storage, layout, &self.begin_early)
    }

    pub fn late(
        &self,
        encoder: &mut D::Encoder,
        storage: &D::Buffer,
        layout: &Layout,
    ) -> Result<()> {
        self.encode(encoder, storage, layout, &self.begin_late)
    }

    fn encode(
        &self,
        encoder: &mut D::Encoder,
        storage: &D::Buffer,
        layout: &Layout,
        begin: &D::Pipeline,
    ) -> Result<()> {
        if storage.size_bytes() / 4 < layout.words {
            return Err(RhiError::Invalid("truncated visibility buffer"));
        }
        if layout.count == 0 {
            return Ok(());
        }
        encoder.dispatch(begin, storage, [1; 3])?;
        let mut size = layout.extent;
        while size != [1, 1] {
            size = half(size);
            encoder.dispatch(
                &self.reduce,
                storage,
                [size[0].div_ceil(8), size[1].div_ceil(8), 1],
            )?;
            if size != [1, 1] {
                // Separate dispatch is a device-wide synchronization point:
                // the next level must see every tile of the previous one.
                encoder.dispatch(&self.advance, storage, [1; 3])?;
            }
        }
        encoder.dispatch(&self.cull, storage, [layout.count.div_ceil(GROUP), 1, 1])
    }
}
