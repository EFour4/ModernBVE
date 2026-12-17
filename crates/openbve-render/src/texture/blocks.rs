//! Encodes UNORM blocks per the Direct3D BC4/BC5 layouts and
//! <https://learn.microsoft.com/windows/win32/direct3d11/bc7-format-mode-reference>.
//! BC7 mode 6 uses one RGBA line per block, with a shared P-bit for
//! each endpoint. The shader only decodes this encoder's mode.

use super::{Compression, RawImageRgba8};

type Block = [[u8; 4]; 16];

pub(super) fn encode(image: &RawImageRgba8, format: Compression) -> Vec<u32> {
    let nx = image.width.div_ceil(4);
    let ny = image.height.div_ceil(4);
    let stride = if format == Compression::Bc4 { 2 } else { 4 };
    let mut words = Vec::with_capacity((3 + stride * nx * ny) as usize);
    words.extend([image.width, image.height, format as u32]);
    let pixels = image.rgba.as_chunks::<4>().0;
    for by in 0..ny {
        for bx in 0..nx {
            let block = std::array::from_fn(|i| {
                let x = (bx * 4 + i as u32 % 4).min(image.width - 1);
                let y = (by * 4 + i as u32 / 4).min(image.height - 1);
                pixels[(y * image.width + x) as usize]
            });
            match format {
                Compression::Bc4 => words.extend(bc4(&block, 0)),
                Compression::Bc5 => {
                    words.extend(bc4(&block, 0));
                    words.extend(bc4(&block, 1));
                }
                Compression::Bc7 => words.extend(bc7(&block)),
            }
        }
    }
    words
}

fn bc4(block: &Block, channel: usize) -> [u32; 2] {
    let (mut lo, mut hi) = (255u64, 0u64);
    for pixel in block {
        let value = u64::from(pixel[channel]);
        lo = lo.min(value);
        hi = hi.max(value);
    }
    let mut packed = hi | (lo << 8);
    if let Some(span) = std::num::NonZeroU64::new(hi - lo) {
        for (i, pixel) in block.iter().enumerate() {
            let q = ((hi - u64::from(pixel[channel])) * 7 + span.get() / 2) / span;
            // Endpoint indices are 0 and 1. Intermediate indices 2..7
            // run from the high endpoint towards the low endpoint.
            let index = match q {
                0 => 0,
                7 => 1,
                _ => q + 1,
            };
            packed |= index << (16 + 3 * i);
        }
    }
    [packed as u32, (packed >> 32) as u32]
}

fn bc7(block: &Block) -> [u32; 4] {
    // Project onto the widest channel. When the block crosses the
    // coverage boundary, preserve the cutout silhouette in preference to
    // RGB precision. The alpha LSB supplies the P-bit at each endpoint.
    let mut lo = block[0];
    let mut hi = block[0];
    for p in block {
        for c in 0..4 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    let mut axis = 3;
    if lo[3] >= 128 || hi[3] < 128 {
        for c in 0..3 {
            if hi[c] - lo[c] > hi[axis] - lo[axis] {
                axis = c;
            }
        }
    }
    let (mut a, mut b) = (block[0], block[0]);
    for &p in block {
        if p[axis] < a[axis] {
            a = p;
        }
        if p[axis] > b[axis] {
            b = p;
        }
    }
    let span = u32::from(b[axis] - a[axis]).max(1);
    let mut indices = block.map(|p| {
        let q = (u32::from(p[axis] - a[axis]) * 15 + span / 2) / span;
        // Choose the adjacent selector if interpolation would change a
        // texel's side of the 0.5 coverage threshold.
        if axis == 3 {
            const WEIGHTS: [u32; 16] =
                [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
            let w = WEIGHTS[q as usize];
            let alpha = (u32::from(a[3]) * (64 - w) + u32::from(b[3]) * w + 32) >> 6;
            if alpha < 128 && p[3] >= 128 {
                return (q + 1).min(15);
            }
            if alpha >= 128 && p[3] < 128 {
                return q.saturating_sub(1);
            }
        }
        q
    });

    // BC7 omits the high selector bit of texel 0. Reverse the endpoints
    // and all selectors if that anchor falls in the upper half.
    if indices[0] >= 8 {
        std::mem::swap(&mut a, &mut b);
        indices = indices.map(|i| 15 - i);
    }
    let mut bits = 1u128 << 6;
    for c in 0..4 {
        bits |= u128::from(a[c] >> 1) << (7 + c * 14);
        bits |= u128::from(b[c] >> 1) << (14 + c * 14);
    }
    bits |= u128::from(a[3] & 1) << 63;
    bits |= u128::from(b[3] & 1) << 64;
    bits |= u128::from(indices[0]) << 65;
    for (i, &selector) in indices.iter().enumerate().skip(1) {
        bits |= u128::from(selector) << (64 + i * 4);
    }
    std::array::from_fn(|i| (bits >> (32 * i)) as u32)
}
