//! Painter-ordered screen-space geometry. Each 32 px tile references only the
//! primitives intersecting its scissor. The swapchain shader composites them
//! directly over scene storage without reading back any rendered pixels.
use crate::RenderError;
use openbve_rhi::{Buffer, BufferKind, CommandEncoder, Device, Queue};

pub type Rect = [i32; 4];
#[derive(Clone, Copy, Default)]
pub struct Sprite {
    pub start: u32,
    pub width: u32,
    pub height: u32,
}
#[derive(Default)]
pub struct Batch {
    size: [u32; 2],
    clips: Vec<Rect>,
    tiles: Vec<Vec<u32>>,
    words: Vec<u32>,
}
fn clip([x, y, w, h]: Rect, [a, b, c, d]: Rect) -> Rect {
    let l = x.max(a);
    let t = y.max(b);
    [l, t, (x + w).min(a + c) - l, (y + h).min(b + d) - t]
}
impl Batch {
    pub fn begin(&mut self, size: [u32; 2]) {
        self.size = size;
        self.words.clear();
        self.clips.clear();
        self.clips.push([0, 0, size[0] as i32, size[1] as i32]);
        self.tiles.resize_with(
            (size[0].div_ceil(32) * size[1].div_ceil(32)) as usize,
            Vec::new,
        );
        for t in &mut self.tiles {
            t.clear();
        }
    }
    pub fn push(&mut self, r: Rect) {
        if let Some(&p) = self.clips.last() {
            self.clips.push(clip(p, r));
        }
    }
    pub fn pop(&mut self) {
        if self.clips.len() > 1 {
            self.clips.pop();
        }
    }
    fn record(&mut self, r: Rect, color: u32, params: [u32; 7]) {
        let Some(&c) = self.clips.last() else { return };
        let [x, y, w, h] = clip(c, r);
        if w <= 0 || h <= 0 || color >> 24 == 0 {
            return;
        }
        let offset = self.words.len() as u32;
        let stride = self.size[0].div_ceil(32);
        for row in (y as u32 / 32)..=((y + h - 1) as u32 / 32) {
            for col in (x as u32 / 32)..=((x + w - 1) as u32 / 32) {
                self.tiles[(row * stride + col) as usize].push(offset);
            }
        }
        self.words.extend([x, y, x + w, y + h].map(|v| v as u32));
        self.words.push(color);
        self.words.extend(params);
    }
    /// Straight-alpha, little-endian RGBA8 tint.
    pub fn sprite(&mut self, r: Rect, s: Sprite, tint: u32) {
        let [x, y, w, h] = r.map(|x| x as u32);
        self.record(r, tint, [s.width, s.height, s.start, x, y, w, h])
    }
    /// Solid rounded rectangle in physical pixels. Keep the original bounds
    /// separate from the scissor so clipping never creates new corners.
    pub fn rounded_rect(&mut self, r: Rect, radius: i32, tint: u32) {
        let [x, y, w, h] = r;
        let radius = radius.min(w / 2).min(h / 2).max(0);
        self.record(r, tint, [0, 1, radius, x, y, w, h].map(|v| v as u32));
    }
    /// Rotate a full-resolution atlas sprite around an arbitrary pivot.
    /// A normalized shift addresses wrapping panel gauge strips.
    pub fn transformed(
        &mut self,
        r: Rect,
        s: Sprite,
        tint: u32,
        pivot: [f32; 2],
        angle: f32,
        shift: [f32; 2],
    ) {
        if r[2] <= 0 || r[3] <= 0 || s.width == 0 || s.height == 0 {
            return;
        }
        let [x, y, w, h] = r.map(|n| n as f32);
        let (sn, cs) = angle.sin_cos();
        let [px, py] = [x + pivot[0] * w, y + pivot[1] * h];
        let cx = px + cs * (x + w * 0.5 - px) - sn * (y + h * 0.5 - py);
        let cy = py + sn * (x + w * 0.5 - px) + cs * (y + h * 0.5 - py);
        let dx = 0.5 * (cs.abs() * w + sn.abs() * h);
        let dy = 0.5 * (sn.abs() * w + cs.abs() * h);
        let bounds = [
            (cx - dx).floor(),
            (cy - dy).floor(),
            (dx * 2.).ceil() + 1.,
            (dy * 2.).ceil() + 1.,
        ]
        .map(|v| v.clamp(-1e8, 1e8) as i32);
        let mark = self.words.len();
        self.record(
            bounds,
            tint,
            [
                s.width,
                0,
                s.start,
                s.height,
                px.to_bits(),
                py.to_bits(),
                cs.to_bits(),
            ],
        );
        if self.words.len() > mark {
            self.words.extend(
                [sn, 1. / w, 1. / h, pivot[0], pivot[1], shift[0], shift[1]].map(f32::to_bits),
            );
        }
    }
    pub fn triangles(&mut self, vertices: &[[i32; 2]], indices: &[u32], color: u32) {
        for t in indices.as_chunks::<3>().0 {
            let (Some(&a), Some(&b), Some(&c)) = (
                vertices.get(t[0] as usize),
                vertices.get(t[1] as usize),
                vertices.get(t[2] as usize),
            ) else {
                continue;
            };
            let dim = |i: usize| {
                let l = a[i].min(b[i]).min(c[i]);
                (l, a[i].max(b[i]).max(c[i]) - l)
            };
            let (x, w) = dim(0);
            let (y, h) = dim(1);
            self.record(
                [x, y, w, h],
                color,
                [0, -1, a[0], a[1], b[0], b[1], c[0]].map(|i| i as u32),
            );
            // The final coordinate is stored after the fixed header.
            self.words.push(c[1] as u32);
        }
    }
    /// Packed trailer consumed by compose.wgsl. The caller appends the scene offset.
    pub fn size_words(&self) -> usize {
        self.tiles.len() + 2 + self.tiles.iter().map(Vec::len).sum::<usize>() + self.words.len() + 8
    }
    pub fn finish(&self, scene: [u32; 2], atlas_len: u32, background: u32) -> Vec<u32> {
        let n = self.tiles.len() + 1;
        let mut v = vec![0; n + 1];
        v[n] = atlas_len;
        for (i, t) in self.tiles.iter().enumerate() {
            v[i] = v.len() as u32;
            v.extend(t);
        }
        v[n - 1] = v.len() as u32;
        v.extend(&self.words);
        v.extend([
            self.size[0],
            self.size[1],
            scene[0],
            scene[1],
            0,
            v.len() as u32,
            background,
        ]);
        v
    }
}

/// Append-only atlas. A growing atlas transfers only newly rasterised texels
/// unless it exceeds the capacity of its current GPU allocation.
pub struct GpuAtlas<D: Device> {
    storage: Option<D::Buffer>,
    sent: u32,
}
impl<D: Device> Default for GpuAtlas<D> {
    fn default() -> Self {
        Self {
            storage: None,
            sent: 0,
        }
    }
}
impl<D: Device> GpuAtlas<D> {
    pub fn update(&mut self, device: &D, pixels: &[u32]) -> Result<(), RenderError> {
        let len = u32::try_from(pixels.len()).map_err(|_| RenderError::Invalid("UI atlas size"))?;
        if len == 0 {
            self.sent = 0;
            return Ok(());
        }
        if let Some(b) = &self.storage
            && b.size_bytes() / 4 >= len
            && self.sent <= len
        {
            if self.sent < len {
                let delta =
                    device.create_buffer(BufferKind::Storage, &pixels[self.sent as usize..])?;
                let mut e = device.create_encoder();
                e.copy_words(&delta, 0, b, self.sent, len - self.sent)?;
                device.queue().submit(e)?;
            }
        } else {
            let mut v = pixels.to_vec();
            v.resize(v.len().next_power_of_two().max(65536), 0);
            self.storage = Some(device.create_buffer(BufferKind::Storage, &v)?);
        }
        self.sent = len;
        Ok(())
    }
    pub fn copy(&self, e: &mut D::Encoder, dst: &D::Buffer, at: u32) -> Result<(), RenderError> {
        if let Some(b) = &self.storage
            && self.sent > 0
        {
            e.copy_words(b, 0, dst, at, self.sent)?;
        }
        Ok(())
    }
    pub fn len_words(&self) -> u32 {
        self.sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scissor_and_tile_order() {
        let mut b = Batch::default();
        b.begin([64, 32]);
        b.push([0, 0, 50, 32]);
        b.push([32, 0, 32, 16]);
        b.sprite([1, 0, 62, 32], Sprite::default(), 0xffffffff);
        b.pop();
        b.triangles(&[[0, 0], [64, 0], [16, 16]], &[0, 1, 2], 0xff0000ff);
        assert_eq!(b.words[..4], [32, 0, 50, 16]);
        assert_eq!(b.tiles, [vec![12], vec![0, 12]]);
    }
}
