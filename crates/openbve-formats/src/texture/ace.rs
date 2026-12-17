//! MSTS ACE. Source: `reference/OpenBVE-master/source/Plugins/Texture.Ace/Plugin.Parser.cs`
//! (DecompressAce, LoadFromUncompressedData, GetColor and the three interpolators)
//! and `reference/OpenBVE-master/source/OpenBveApi/Graphics/Colors.Color32.cs`.
//! A raw or inflated body starts immediately after the 16-byte SIMISA envelope.
//! All offsets below are relative to this body, including non-sequential rows.

use super::{MAX_BYTES, SourceLayout, finish, rgba_len};
use crate::common::{FormatError, RawImageRgba8};
use flate2::bufread::DeflateDecoder;
use std::{borrow::Cow, io::Read};

fn invalid(reason: &str) -> FormatError {
    FormatError::Invalid(format!("ACE: {reason}"))
}

fn word(bytes: &[u8], offset: usize) -> Result<u32, FormatError> {
    bytes
        .get(offset..)
        .and_then(|tail| tail.first_chunk::<4>())
        .copied()
        .map(u32::from_le_bytes)
        .ok_or_else(|| invalid("truncated 32-bit field"))
}

fn body(bytes: &[u8]) -> Result<Cow<'_, [u8]>, FormatError> {
    let (header, data) = bytes
        .split_at_checked(16)
        .ok_or_else(|| invalid("missing header"))?;
    if header == b"SIMISA@@@@@@@@@@" {
        return Ok(Cow::Borrowed(data));
    }
    if !header.starts_with(b"SIMISA@F") || !header.ends_with(b"@@@@") {
        return Err(invalid("invalid signature"));
    }
    let expected = word(header, 8)? as usize;
    if expected > MAX_BYTES {
        return Err(invalid("expanded stream exceeds texture allocation limit"));
    }
    let [cmf, flg, deflated @ ..] = data else {
        return Err(invalid("missing zlib header"));
    };
    if cmf & 15 != 8 || !u16::from_be_bytes([*cmf, *flg]).is_multiple_of(31) {
        return Err(invalid("invalid zlib header"));
    }
    // DecompressAce checks the header, then reads the raw deflate stream.
    // Legacy streams need not have an Adler-32 trailer.
    let mut output = Vec::new();
    DeflateDecoder::new(deflated)
        .take(expected as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|e| invalid(&e.to_string()))?;
    if output.len() != expected {
        return Err(invalid("incorrect inflated length"));
    }
    Ok(Cow::Owned(output))
}

pub(super) fn decode(
    bytes: &[u8],
    key: Option<[u8; 3]>,
) -> Result<(RawImageRgba8, SourceLayout), FormatError> {
    let data = body(bytes)?;
    if word(&data, 0)? != 1 {
        return Err(invalid("invalid data marker"));
    }
    let width = word(&data, 8)?;
    let height = word(&data, 12)?;
    let kind = word(&data, 16)?;
    let channels = word(&data, 20)?;
    if !(3..=5).contains(&channels) {
        return Err(invalid("invalid channel count"));
    }
    let length = rgba_len(width, height)?;
    // Fixed fields plus 16 bytes per channel. The C# reader skips 80,
    // 96 or 112 bytes after its last metadata field.
    let header_len = 152 + 16 * channels as usize;
    let w = width as usize;
    let h = height as usize;
    let rgba = match (kind, channels) {
        (14, 3) | (16, 4) | (17, 5) => planar(&data, header_len, w, h, channels, length)?,
        (18, 3 | 4) => dxt1(&data, header_len, w, h, channels == 4, length)?,
        _ => {
            return Err(FormatError::Unsupported(format!(
                "ACE type {kind}, {channels} channels"
            )));
        }
    };
    let fill = if channels == 3 {
        SourceLayout::Rgb
    } else {
        SourceLayout::Rgba
    };
    Ok((finish(width, height, rgba, key, fill)?, fill))
}

fn planar(
    data: &[u8],
    table: usize,
    w: usize,
    h: usize,
    channels: u32,
    length: usize,
) -> Result<Vec<u8>, FormatError> {
    let min_row = table + 4 * h;
    if min_row > data.len() {
        return Err(invalid("truncated row offsets"));
    }
    let mask_width = if channels == 3 { 0 } else { w.div_ceil(8) };
    let row_length = 3 * w + mask_width + if channels == 5 { w } else { 0 };
    let mut rgba = Vec::new();
    for y in 0..h {
        let offset = word(data, table + 4 * y)? as usize;
        if offset < min_row {
            return Err(invalid("row points into header"));
        }
        let row = data
            .get(offset..)
            .and_then(|tail| tail.get(..row_length))
            .ok_or_else(|| invalid("truncated pixel row"))?;
        if y == 0 {
            rgba.try_reserve_exact(length)
                .map_err(|_| invalid("could not allocate pixel buffer"))?;
        }
        let (red, rest) = row.split_at(w);
        let (green, rest) = rest.split_at(w);
        let (blue, rest) = rest.split_at(w);
        let (mask, alphas) = rest.split_at(mask_width);
        for x in 0..w {
            // Five-channel images store an unused mask before the alpha plane.
            let alpha = match channels {
                5 => alphas[x],
                4 if mask[x / 8] & (0x80 >> (x % 8)) == 0 => 0,
                _ => 255,
            };
            rgba.extend_from_slice(&[red[x], green[x], blue[x], alpha]);
        }
    }
    Ok(rgba)
}

// C# shifts RGB565 directly, so white expands to (248,252,248).
fn color(code: u16) -> [u8; 4] {
    [
        ((code >> 11) << 3) as u8,
        (((code >> 5) & 63) << 2) as u8,
        ((code & 31) << 3) as u8,
        255,
    ]
}

fn mix(a: [u8; 4], b: [u8; 4], wa: u16, wb: u16) -> [u8; 4] {
    std::array::from_fn(|i| ((wa * u16::from(a[i]) + wb * u16::from(b[i])) / (wa + wb)) as u8)
}

fn dxt1(
    data: &[u8],
    table: usize,
    w: usize,
    h: usize,
    has_alpha: bool,
    length: usize,
) -> Result<Vec<u8>, FormatError> {
    // mipmapOffset0 is relative to the ACE body and points at the mip's
    // four-byte length. Only the full-resolution level is loaded.
    let offset = (word(data, table)? as usize)
        .checked_add(4)
        .ok_or_else(|| invalid("mipmap offset overflow"))?;
    if offset < table + 8 {
        return Err(invalid("mipmap points into header"));
    }
    let columns = w.div_ceil(4);
    let size = columns * h.div_ceil(4) * 8;
    let blocks = data
        .get(offset..)
        .and_then(|tail| tail.get(..size))
        .ok_or_else(|| invalid("truncated DXT1 blocks"))?;
    let mut rgba = vec![0; length];
    for (index, block) in blocks.as_chunks::<8>().0.iter().enumerate() {
        let a = u16::from_le_bytes([block[0], block[1]]);
        let b = u16::from_le_bytes([block[2], block[3]]);
        let (c0, c1) = (color(a), color(b));
        let colors = if a > b {
            [c0, c1, mix(c0, c1, 2, 1), mix(c0, c1, 1, 2)]
        } else {
            [
                c0,
                c1,
                mix(c0, c1, 1, 1),
                [0, 0, 0, if has_alpha { 0 } else { 255 }],
            ]
        };
        let left = index % columns * 4;
        let top = index / columns * 4;
        for dy in 0..4.min(h - top) {
            let selectors = block[4 + dy];
            for dx in 0..4.min(w - left) {
                let i = ((top + dy) * w + left + dx) * 4;
                let choice = (selectors >> (2 * dx)) & 3;
                rgba[i..i + 4].copy_from_slice(&colors[usize::from(choice)]);
            }
        }
    }
    Ok(rgba)
}
