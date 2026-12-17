use super::{Compression, RawImageRgba8, TextureError};
use openbve_formats::TransparencyClass;

pub(crate) fn validate(image: &RawImageRgba8) -> Result<(), TextureError> {
    // Match openbve-formats' expanded image ceiling. This also bounds all
    // pixel offsets, the 64-bit area sums and the RHI word count.
    let n = image.rgba.len();
    if n == 0
        || n > 512 * 1024 * 1024
        || !n.is_multiple_of(4)
        || u64::from(image.width) * u64::from(image.height) != (n / 4) as u64
    {
        return Err(TextureError::Image);
    }
    Ok(())
}

pub(crate) fn levels(
    image: RawImageRgba8,
    format: Compression,
) -> Result<Vec<RawImageRgba8>, TextureError> {
    build_levels(image, format == Compression::Bc7)
}

/// Native RGBA8 texture arrays share the colour filter with BC7 inputs,
/// but never pass through the block encoder.
pub(crate) fn rgba_levels(image: RawImageRgba8) -> Result<Vec<RawImageRgba8>, TextureError> {
    build_levels(image, true)
}

fn build_levels(image: RawImageRgba8, color: bool) -> Result<Vec<RawImageRgba8>, TextureError> {
    validate(&image)?;
    let mut levels = vec![image];
    while let Some(last) = levels.last() {
        if last.width == 1 && last.height == 1 {
            break;
        }
        levels.push(downsample(
            last,
            color,
            (last.width / 2).max(1),
            (last.height / 2).max(1),
        ));
    }
    // Apply scaling only after generating the unscaled pyramid. Otherwise
    // clipping the intermediate levels biases every subsequent mip.
    if color && levels[0].transparency == TransparencyClass::PartialCutout {
        let base = levels[0].rgba.as_chunks::<4>().0.iter();
        let pixels = base.len() as u64;
        let covered = base.filter(|p| p[3] >= 128).count() as u64;
        for level in &mut levels[1..] {
            scale_coverage(&mut level.rgba, covered, pixels);
        }
    }
    Ok(levels)
}

// OpenBVE assets/Shaders/default.frag:292–300 centers the alpha-to-coverage
// ramp on 0.5. Count the possible thresholds from a histogram and minimize
// absolute coverage error, preferring no scaling for ties (e.g. a 1x1 mip).
fn scale_coverage(rgba: &mut [u8], covered: u64, pixels: u64) {
    let mut bins = [0u64; 256];
    for p in rgba.as_chunks::<4>().0 {
        bins[p[3] as usize] += 1;
    }
    let goal = covered * (rgba.len() / 4) as u64;
    let mut count = 0;
    let mut best = (u64::MAX, 0);
    let mut threshold = 128;
    for t in (1usize..=256).rev() {
        if t < 256 {
            count += bins[t];
        }
        let rank = ((count * pixels).abs_diff(goal), t.abs_diff(128));
        if rank < best {
            best = rank;
            threshold = t;
        }
    }
    if threshold != 128 {
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = ((*alpha as usize * 128) / threshold).min(255) as u8;
        }
    }
}

// Overlap of each source cell with a destination footprint in a common
// integer grid. Odd edges are included with their correct fractional area.
fn taps(dst: u32, src_size: u32, dst_size: u32) -> impl Iterator<Item = (u32, u64)> {
    let low = u64::from(dst) * u64::from(src_size);
    let high = low + u64::from(src_size);
    let step = u64::from(dst_size);
    (low / step..high.div_ceil(step)).map(move |i| {
        let weight = high.min((i + 1) * step) - low.max(i * step);
        (i as u32, weight)
    })
}

/// Fit an image to a layer without discarding texels on an axis that
/// already fits. Reuse the mip kernel for NPOT and keyed-alpha edges.
pub(crate) fn fit_layer(
    src: &RawImageRgba8,
    width: u32,
    height: u32,
) -> Result<RawImageRgba8, TextureError> {
    validate(src)?;
    if width == 0 || height == 0 {
        return Err(TextureError::Image);
    }
    let mut image = downsample(src, true, width.min(src.width), height.min(src.height));
    if src.transparency == TransparencyClass::PartialCutout {
        let pixels = src.rgba.as_chunks::<4>().0;
        let covered = pixels.iter().filter(|p| p[3] >= 128).count() as u64;
        scale_coverage(&mut image.rgba, covered, pixels.len() as u64);
    }
    Ok(image)
}

fn downsample(src: &RawImageRgba8, color: bool, width: u32, height: u32) -> RawImageRgba8 {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    // Exact mean for the common 2x2 case. Preserve even fully transparent
    // hidden RGB, and avoid 64-bit overlap/division for the 4 equal weights.
    if width * 2 == src.width && height * 2 == src.height {
        let row = src.width as usize * 4;
        for rows in src.rgba.chunks_exact(2 * row) {
            let (a, b) = rows.split_at(row);
            for (top, bottom) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
                let p = |c: usize| [top[c], top[c + 4], bottom[c], bottom[c + 4]].map(u32::from);
                let alpha = p(3);
                let sum = alpha.iter().sum::<u32>();
                let simple = !color || sum == 0 || sum == 1020;
                for channel in 0..3 {
                    let values = p(channel);
                    let out = if simple {
                        (values.iter().sum::<u32>() + 2) / 4
                    } else {
                        let weighted = values
                            .into_iter()
                            .zip(alpha)
                            .map(|(v, a)| v * a)
                            .sum::<u32>();
                        (weighted + sum / 2) / sum
                    };
                    rgba.push(out as u8);
                }
                rgba.push(((sum + 2) / 4) as u8);
            }
        }
        return RawImageRgba8 {
            width,
            height,
            rgba,
            transparency: src.transparency,
        };
    }
    let area = u64::from(src.width) * u64::from(src.height);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u64; 4];
            let mut hidden = [0u64; 3];
            for (sy, wy) in taps(y, src.height, height) {
                for (sx, wx) in taps(x, src.width, width) {
                    let i = ((sy * src.width + sx) * 4) as usize;
                    let pixel = &src.rgba[i..i + 4];
                    // Straight alpha in memory. Integrate premultiplied
                    // color for BC7 to avoid key-color bleed. BC4/5 carry
                    // independent data channels, even for zero alpha.
                    let weight = wx * wy;
                    let alpha = if color { u64::from(pixel[3]) } else { 1 };
                    for c in 0..3 {
                        sum[c] += weight * alpha * u64::from(pixel[c]);
                        if alpha == 0 {
                            hidden[c] += weight * u64::from(pixel[c]);
                        }
                    }
                    sum[3] += weight * u64::from(pixel[3]);
                }
            }
            // Preserve OpenBVE's propagated key fill for fully transparent
            // footprints too. Adjacent bilinear samples use this RGB.
            let divisor = if color && sum[3] == 0 {
                sum[..3].copy_from_slice(&hidden);
                area
            } else if color {
                sum[3]
            } else {
                area
            };
            for &value in &sum[..3] {
                rgba.push(((value + divisor / 2) / divisor) as u8);
            }
            rgba.push(((sum[3] + area / 2) / area) as u8);
        }
    }
    RawImageRgba8 {
        width,
        height,
        rgba,
        transparency: src.transparency,
    }
}
