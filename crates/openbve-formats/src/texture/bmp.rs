//! Windows DIB metadata repair adapted from Studio's bve-formats/src/texture.rs.
//! Palette detection follows Plugins/Texture.BmpGifJpegPngTiff/BMP/BmpDecoder.cs
//! and the default colors in OpenBveApi/Graphics/Colors.ColorPalettes.cs.

fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

// image assumes a full 2^bpp table when biClrUsed is zero. Keep its pixel
// decoder (including RLE and top-down rows), supplying the actual table only
// when BmpDecoder.AttemptToFindColorTable would interpret the gap differently.
pub(super) fn normalize_palette(bytes: &[u8]) -> Option<Vec<u8>> {
    let dib = word(bytes, 14)?;
    if !matches!(dib, 40 | 64 | 108) || word(bytes, 46)? != 0 {
        return None;
    }
    let bits = u16::from_le_bytes(bytes.get(28..30)?.try_into().ok()?);
    if !matches!(bits, 1 | 4 | 8) {
        return None;
    }
    let start = 14 + dib as usize;
    let offset = word(bytes, 10)? as usize;
    let gap = bytes.get(start..offset)?;
    let count = 1_usize << bits;
    let present = gap.len() >= 8 && gap.iter().any(|&c| c != gap[0] || !matches!(c, 0 | 255));
    if present && gap.len() >= count * 4 {
        return None;
    }
    let pixels = bytes.get(offset..)?;
    let new_offset = start + count * 4;
    let size = new_offset.checked_add(pixels.len())?;
    if size > super::MAX_BYTES {
        return None;
    }
    let mut fixed = Vec::with_capacity(size);
    fixed.extend_from_slice(&bytes[..start]);
    fixed[2..6].copy_from_slice(&(size as u32).to_le_bytes());
    fixed[10..14].copy_from_slice(&(new_offset as u32).to_le_bytes());
    if present {
        // Missing indices read as black in the default compatibility mode.
        fixed.extend_from_slice(&gap[..gap.len() / 4 * 4]);
        fixed.resize(new_offset, 0);
    } else {
        for i in 0..count {
            let [r, g, b] = default_color(bits, i);
            fixed.extend_from_slice(&[b, g, r, 0]);
        }
    }
    fixed.extend_from_slice(pixels);
    Some(fixed)
}

fn default_color(bits: u16, index: usize) -> [u8; 3] {
    const WINDOWS_16: [[u8; 3]; 16] = [
        [0; 3],
        [128, 0, 0],
        [0, 128, 0],
        [128, 128, 0],
        [0, 0, 128],
        [128, 0, 128],
        [0, 128, 128],
        [192; 3],
        [128; 3],
        [255, 0, 0],
        [0, 255, 0],
        [255, 255, 0],
        // Entries 12 and 14 are both blue in the reference.
        [0, 0, 255],
        [255, 0, 255],
        [0, 0, 255],
        [255; 3],
    ];
    const GREEN: [u8; 7] = [0, 43, 85, 128, 170, 213, 255];
    match bits {
        1 => [255 * index as u8; 3],
        4 => WINDOWS_16[index],
        // Windows256ColorPalette is a 6 x 7 x 6 cube followed by black.
        8 if index < 252 => [
            (index % 6) as u8 * 51,
            GREEN[index / 6 % 7],
            (index / 42) as u8 * 51,
        ],
        _ => [0; 3],
    }
}
