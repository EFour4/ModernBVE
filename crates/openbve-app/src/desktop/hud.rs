use super::View;
use anyhow::{Result, ensure};

const INK: u32 = 0x0c1724;
const TEXT: u32 = 0xeff6ff;
const ACCENT: u32 = 0x5ae1c4;

/// Five columns per character, top pixel in the low bit. No system fonts
/// or device-specific text rendering are needed for the diagnostics.
pub(super) fn glyph(c: char) -> [u8; 5] {
    match c.to_ascii_uppercase() {
        'A' => [126, 9, 9, 9, 126],
        'B' => [127, 73, 73, 73, 54],
        'C' => [62, 65, 65, 65, 34],
        'D' => [127, 65, 65, 65, 62],
        'E' => [127, 73, 73, 73, 65],
        'F' => [127, 9, 9, 9, 1],
        'G' => [62, 65, 73, 73, 58],
        'H' => [127, 8, 8, 8, 127],
        'I' => [0, 65, 127, 65, 0],
        'J' => [32, 64, 65, 63, 1],
        'K' => [127, 8, 20, 34, 65],
        'L' => [127, 64, 64, 64, 64],
        'M' => [127, 2, 12, 2, 127],
        'N' => [127, 4, 8, 16, 127],
        'O' => [62, 65, 65, 65, 62],
        'P' => [127, 9, 9, 9, 6],
        'Q' => [62, 65, 81, 33, 94],
        'R' => [127, 9, 25, 41, 70],
        'S' => [38, 73, 73, 73, 50],
        'T' => [1, 1, 127, 1, 1],
        'U' => [63, 64, 64, 64, 63],
        'V' => [31, 32, 64, 32, 31],
        'W' => [63, 64, 56, 64, 63],
        'X' => [99, 20, 8, 20, 99],
        'Y' => [3, 4, 120, 4, 3],
        'Z' => [97, 81, 73, 69, 67],
        '0' => [62, 81, 73, 69, 62],
        '1' => [0, 66, 127, 64, 0],
        '2' => [98, 81, 73, 73, 70],
        '3' => [34, 65, 73, 73, 54],
        '4' => [24, 20, 18, 127, 16],
        '5' => [39, 69, 69, 69, 57],
        '6' => [62, 73, 73, 73, 48],
        '7' => [1, 113, 9, 5, 3],
        '8' => [54, 73, 73, 73, 54],
        '9' => [6, 73, 73, 73, 62],
        ' ' => [0; 5],
        '.' => [0, 96, 96, 0, 0],
        ':' => [0, 54, 54, 0, 0],
        ',' => [0, 64, 48, 0, 0],
        '/' => [96, 16, 8, 4, 3],
        '+' => [8, 8, 62, 8, 8],
        '-' => [8; 5],
        '_' => [64; 5],
        '=' => [20; 5],
        '%' => [35, 19, 8, 100, 98],
        '|' => [0, 0, 127, 0, 0],
        '(' => [0, 28, 34, 65, 0],
        ')' => [0, 65, 34, 28, 0],
        '[' => [0, 127, 65, 65, 0],
        ']' => [0, 65, 65, 127, 0],
        '!' => [0, 0, 95, 0, 0],
        '<' => [8, 20, 34, 65, 0],
        '>' => [0, 65, 34, 20, 8],
        _ => [2, 1, 81, 9, 6],
    }
}

pub(super) const HELP: &str =
    "F1-3 VIEW   Z/A POWER   ./, BRAKE   / EMERGENCY   F/V REV   CTRL+A AI   F10 HUD";

struct Canvas<'a> {
    buffer: &'a mut [u32],
    width: usize,
    scale: usize,
}

impl Canvas<'_> {
    fn row(&mut self, y: usize, message: &str, color: u32) {
        let scale = self.scale;
        let length = ((message.chars().count() * 6 + 8) * scale).min(self.width);
        for (line, pixels) in self
            .buffer
            .chunks_exact_mut(self.width)
            .skip(y)
            .take(11 * scale)
            .enumerate()
        {
            pixels[..length].fill(INK);
            pixels[..scale].fill(ACCENT);
            let row = line / scale;
            if !(2..9).contains(&row) {
                continue;
            }
            for (index, c) in message.chars().enumerate() {
                let left = (index * 6 + 4) * scale;
                if left + 5 * scale > length {
                    break;
                }
                for (column, bits) in glyph(c).into_iter().enumerate() {
                    if bits & (1 << (row - 2)) != 0 {
                        let start = left + column * scale;
                        pixels[start..start + scale].fill(color);
                    }
                }
            }
        }
    }
}

/// Preserve camera aspect on resize and draw text at native window resolution.
pub(super) fn compose(
    view: &View,
    [width, height]: [u32; 2],
    output: &mut Vec<u32>,
    fps: Option<f64>,
) -> Result<()> {
    let (w, h) = (width as usize, height as usize);
    let (sw, sh) = (view.width as usize, view.height as usize);
    ensure!(
        sw > 0 && sh > 0 && sw * sh == view.pixels.len(),
        "invalid frame dimensions"
    );
    ensure!(w > 0 && h > 0, "empty window");
    let tw = (h * sw / sh).clamp(1, w);
    let th = (w * sh / sw).clamp(1, h);
    let left = (w - tw) / 2;
    let top = (h - th) / 2;
    output.resize(w * h, INK);
    output.fill(INK);
    for (y, line) in output.chunks_exact_mut(w).skip(top).take(th).enumerate() {
        let src = (y * sh / th) * sw;
        let dst = &mut line[left..left + tw];
        if tw == sw {
            dst.copy_from_slice(&view.pixels[src..src + sw]);
        } else {
            for (x, pixel) in dst.iter_mut().enumerate() {
                *pixel = view.pixels[src + x * sw / tw];
            }
        }
    }
    if let Some(fps) = fps {
        let scale = (w / 520).clamp(1, 4);
        let mut canvas = Canvas {
            buffer: output,
            width: w,
            scale,
        };
        canvas.row(
            0,
            &format!("OPENBVE / {:?}   {fps:.0} FPS", view.camera),
            ACCENT,
        );
        let step = 11 * scale;
        for (row, message) in view.diagnostics.iter().enumerate() {
            canvas.row((row + 1) * step, message, TEXT);
        }
        if h >= (view.diagnostics.len() + 2) * step {
            canvas.row(h - step, HELP, TEXT);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;

    #[test]
    fn readback_orientation_letterboxing_and_diagnostics_survive_resize() -> Result<()> {
        let mut frame = Vec::new();
        let mut view = View {
            pixels: vec![1, 2, 3, 4],
            width: 2,
            height: 2,
            diagnostics: vec!["12 KM/H".into()],
            camera: Camera::Cab,
        };
        compose(&view, [4, 2], &mut frame, None)?;
        assert_eq!(frame, [INK, 1, 2, INK, INK, 3, 4, INK]);
        compose(&view, [4, 4], &mut frame, None)?;
        assert_eq!(&frame[..4], [1, 1, 2, 2]);
        assert_eq!(&frame[12..], [3, 3, 4, 4]);
        compose(&view, [240, 96], &mut frame, Some(60.0))?;
        assert!(frame[..240 * 11].contains(&ACCENT));
        assert!(frame[240 * 11..240 * 22].contains(&TEXT));
        compose(&view, [1, 1], &mut frame, Some(0.0))?;
        assert_eq!(frame.len(), 1);
        view.width = 3;
        assert!(compose(&view, [4, 2], &mut frame, None).is_err());
        Ok(())
    }
}
