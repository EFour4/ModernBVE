//! Native material array. OpenBveApi/Textures/Textures.Functions.cs:559–578
//! applies the exact RGB key before LibRender2/Textures/TextureManager.cs:792–814
//! uploads the level-zero image and generates mips. Keep keyed alpha intact
//! and store premultiplied color so hardware filtering never mixes hidden RGB.
use crate::{
    Draw,
    RenderError::Invalid,
    Surface,
    frame::Result,
    texture::{Compression, mips},
};
use openbve_formats::{BlendMode, GlowAttenuation, Material, RawImageRgba8, TransparencyClass};
use openbve_rhi::{BufferKind, Device, Shader, TextureArray};
use std::collections::VecDeque;

mod groups;

/// Zero-based index in the current renderer's set of decoded images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageId(pub usize);

#[derive(Debug, Clone, Copy)]
pub struct MaterialState {
    pub day: Option<ImageId>,
    pub night: Option<ImageId>,
    /// Per-axis repeat (true) or clamp to edge (false).
    pub wrap: [bool; 2],
    /// Evaluated TextureShiftX/Y vectors, combined by AnimatedObject.cs:383–410.
    pub texture_shift: [f32; 2],
    /// Active timetable, replacing both textures without rebuilding the atlas.
    pub texture_override: Option<ImageId>,
    /// Saturated blend from object darkness and ambient lighting.
    pub night_blend: f32,
    /// Legacy AddFace hides the reverse side. AddFace2 keeps both.
    pub cull_back_face: bool,
    glow: f32,
    emission: [u8; 3],
    unlit: bool,
    additive: bool,
    cross_fade: bool,
    no_shadow: bool,
}

impl MaterialState {
    /// Supply the material's color separately through Draw::color.
    pub fn new(material: &Material, day: Option<ImageId>, night: Option<ImageId>) -> Self {
        let distance = f32::from(material.glow_half_distance.min(4095));
        Self {
            day,
            night,
            wrap: material.wrap.unwrap_or_default(),
            texture_shift: [0.; 2],
            texture_override: None,
            night_blend: 0.,
            // Signed half-distance encodes the exponent in Glow.GetDistanceFactor.
            cull_back_face: false,
            glow: match material.glow_attenuation {
                GlowAttenuation::None => 0.,
                GlowAttenuation::DivideExponent2 => distance,
                GlowAttenuation::DivideExponent4 => -distance,
            },
            emission: if material.emissive_enabled {
                let [r, g, b, _] = material.emissive;
                [r, g, b]
            } else {
                [0; 3]
            },
            unlit: material.disable_lighting,
            additive: material.blend == BlendMode::Additive,
            cross_fade: material.cross_fade,
            no_shadow: material.no_shadow,
        }
    }
}

struct Layer {
    address: u32,
    class: TransparencyClass,
    mask: u32,
}

/// The depth and color passes share a single pipeline and its texture
/// arrays. Both raster and inline shadows use a compact 1-bit base-level mask.
pub(crate) struct Materials<D: Device> {
    pipeline: Option<D::Pipeline>,
    pub masks: Option<D::Buffer>,
    layers: Vec<Layer>,
}

pub(crate) const MATERIAL_WORDS: usize = 10;

/// Leave memory for the active and incoming pages, geometry, acceleration
/// structures, composition and history. UMA drivers may report zero VRAM.
pub fn default_texture_budget(vram_bytes: u64) -> u64 {
    if vram_bytes == 0 {
        512 << 20
    } else {
        (vram_bytes / 3).clamp(64 << 20, 6 << 30)
    }
}

/// Only CPU-owned data. Suitable for preparation on a route loader thread.
pub struct PreparedTextures {
    arrays: VecDeque<TextureArray>,
    layers: Vec<Layer>,
    masks: Vec<u32>,
    program: openbve_rhi::MaterialProgram,
}

pub struct TextureUpload<D: Device> {
    prepared: PreparedTextures,
    active: Option<openbve_rhi::ArrayUpload<D::Uploaded>>,
    stream: Option<Box<dyn openbve_rhi::ArrayStream<D::Uploaded>>>,
    mask_cursor: openbve_rhi::BufferUpload<D::Buffer>,
    uploaded: Vec<D::Uploaded>,
    pub(crate) ready: Option<Materials<D>>,
}

impl PreparedTextures {
    pub fn compile_for<D: Device>(&self) -> Result<()> {
        Ok(D::compile_material(&self.program)?)
    }
    pub fn new(images: Vec<RawImageRgba8>, budget_bytes: u64, pinned: &[ImageId]) -> Result<Self> {
        let (arrays, layers, masks) = prepare(images, budget_bytes, pinned)?;
        let lookup = groups::lookup_shader(arrays.len());
        let source = [
            crate::texture::SAMPLE_WGSL,
            include_str!("material.wgsl"),
            &lookup,
            include_str!("raster.wgsl"),
        ]
        .join("\n");
        let program =
            openbve_rhi::MaterialProgram::new(Shader::new(&source, "shade"), arrays.len())?;
        Ok(Self {
            arrays: arrays.into(),
            layers,
            masks,
            program,
        })
    }
    pub fn bytes(&self) -> u64 {
        self.arrays
            .iter()
            .map(|image| image.rgba.len() as u64)
            .sum::<u64>()
            + 4 * self.masks.len() as u64
    }
    pub fn uploads(&self) -> usize {
        self.arrays.len()
    }
    pub fn begin_upload<D: Device>(self) -> TextureUpload<D> {
        TextureUpload {
            prepared: self,
            active: None,
            stream: None,
            mask_cursor: Default::default(),
            uploaded: Vec::new(),
            ready: None,
        }
    }
}

impl<D: Device> TextureUpload<D> {
    pub fn remaining_bytes(&self) -> u64 {
        self.prepared
            .bytes()
            .saturating_sub(self.mask_cursor.sent())
            + self
                .stream
                .as_ref()
                .map_or(0, |stream| stream.remaining_bytes())
            + self
                .active
                .as_ref()
                .map_or(0, |transfer| transfer.remaining_bytes())
    }

    pub fn advance(&mut self, device: &D, byte_budget: u64) -> Result<bool> {
        if self.ready.is_some() {
            return Ok(true);
        }
        if byte_budget == 0 {
            return Ok(false);
        }
        if byte_budget != u64::MAX
            && self.stream.is_none()
            && self.active.is_none()
            && self.uploaded.is_empty()
            && !self.prepared.arrays.is_empty()
        {
            self.stream = device.stream_arrays(&mut self.prepared.arrays)?;
        }
        if let Some(stream) = &mut self.stream {
            let Some(images) = stream.pump(byte_budget)? else {
                return Ok(false);
            };
            self.uploaded = images;
            self.stream = None;
            return Ok(false);
        }
        let mut remaining = byte_budget;
        loop {
            if self.active.is_none() {
                let Some(array) = self.prepared.arrays.pop_front() else {
                    break;
                };
                self.active = Some(openbve_rhi::ArrayUpload::new(array)?);
            }
            let transfer = self
                .active
                .as_mut()
                .ok_or(Invalid("missing upload cursor"))?;
            let size = transfer.remaining_bytes();
            // Leave the last partial allocation for the next full quota.
            if remaining < byte_budget && remaining < size {
                return Ok(false);
            }
            let Some(array) = transfer.advance(device, remaining)? else {
                return Ok(false);
            };
            self.uploaded.push(array);
            if let Some(completed) = self.active.take() {
                let source = completed.into_source();
                if source.rgba.len() >= 64 << 20 {
                    let _ = std::thread::Builder::new()
                        .name("release-staging".into())
                        .spawn(move || drop(source));
                }
            }
            remaining = remaining.saturating_sub(size);
        }
        if remaining < byte_budget && remaining < 4 * self.prepared.masks.len() as u64 {
            return Ok(false);
        }
        let masks = if self.prepared.masks.is_empty() {
            None
        } else {
            if remaining == byte_budget {
                remaining = remaining.max(4);
            }
            let Some(mask) = self.mask_cursor.advance(
                device,
                BufferKind::Storage,
                &self.prepared.masks,
                &mut remaining,
            )?
            else {
                return Ok(false);
            };
            Some(mask)
        };
        let pipeline =
            device.bind_material(&self.prepared.program, std::mem::take(&mut self.uploaded))?;
        self.ready = Some(Materials {
            pipeline: Some(pipeline),
            masks,
            layers: std::mem::take(&mut self.prepared.layers),
        });
        self.prepared.masks = Vec::new();
        Ok(true)
    }
    pub(crate) fn finish(self) -> Result<Materials<D>> {
        self.ready.ok_or(Invalid("material upload incomplete"))
    }
}

impl<D: Device> TextureUpload<D> {
    pub fn transferring_on_worker(&self) -> bool {
        self.stream.is_some()
    }
}

impl<D: Device> Materials<D> {
    pub(crate) fn caster(&self, state: Option<MaterialState>) -> Result<Option<bool>> {
        let Some(s) = state else {
            return Ok(Some(false));
        };
        if s.no_shadow || s.additive || s.glow != 0. {
            return Ok(None);
        }
        let mut cutout = false;
        for id in [
            s.texture_override.or(s.day),
            s.night.filter(|_| s.texture_override.is_none()),
        ]
        .into_iter()
        .flatten()
        {
            match self
                .layers
                .get(id.0)
                .ok_or(Invalid("material image index"))?
                .class
            {
                TransparencyClass::SmoothAlpha => return Ok(None),
                TransparencyClass::PartialCutout => cutout = true,
                _ => {}
            }
        }
        Ok(Some(cutout))
    }
    pub fn empty() -> Self {
        Self {
            pipeline: None,
            masks: None,
            layers: Vec::new(),
        }
    }

    /// A renderer is often constructed before route loading. Avoid compiling
    /// the shader twice when set_textures is called before the first frame.
    pub fn pipeline(&mut self, device: &D) -> Result<&D::Pipeline> {
        if self.pipeline.is_none() {
            *self = Self::upload(device, Vec::new())?;
        }
        self.pipeline
            .as_ref()
            .ok_or(Invalid("missing raster pipeline"))
    }

    pub fn upload(device: &D, images: Vec<RawImageRgba8>) -> Result<Self> {
        let mut upload = PreparedTextures::new(
            images,
            default_texture_budget(device.adapter_info().vram_bytes),
            &[],
        )?
        .begin_upload();
        upload.advance(device, u64::MAX)?;
        upload.finish()
    }

    /// LibRender2/Objects/ObjectLibrary.cs ClassifyFace, extended for
    /// coverage-sampled binary masks and weighted blended translucency.
    pub fn pack(&self, draw: &Draw<'_>) -> Result<(Surface, [u32; MATERIAL_WORDS])> {
        let Some(state) = draw.material else {
            return Ok((draw.surface, [0; MATERIAL_WORDS]));
        };
        if draw.mip.is_some()
            || !state.texture_shift.iter().all(|v| v.is_finite())
            || !(0.0..=1.0).contains(&state.night_blend)
        {
            return Err(Invalid("material state"));
        }
        let day = state.texture_override.or(state.day);
        let night = state
            .night
            .filter(|id| state.texture_override.is_none() && Some(*id) != day);
        let mut surface = draw.surface;
        let mut descriptor = |id: Option<ImageId>| -> Result<(u32, u32)> {
            let Some(ImageId(index)) = id else {
                return Ok((0, 0));
            };
            let layer = self
                .layers
                .get(index)
                .ok_or(Invalid("material image index"))?;
            surface = match (surface, layer.class) {
                (Surface::Glass, _) | (_, TransparencyClass::SmoothAlpha) => Surface::Glass,
                (Surface::Cutout, _) | (_, TransparencyClass::PartialCutout) => Surface::Cutout,
                _ => Surface::Opaque,
            };
            Ok((layer.address, layer.mask))
        };
        let (day, day_mask) = descriptor(day)?;
        let (night, night_mask) = descriptor(night)?;
        if draw.color[3] < 255
            || state.additive
            || state.glow != 0.
            || (night != 0 && state.cross_fade && state.night_blend > 0. && state.night_blend < 1.)
        {
            surface = Surface::Glass;
        }
        let [r, g, b] = state.emission;
        let flags = u32::from(state.wrap[0])
            | (u32::from(state.wrap[1]) << 1)
            | (u32::from(state.unlit) << 2)
            | (u32::from(state.additive) << 3)
            | (u32::from(state.cross_fade) << 4)
            | (u32::from(state.no_shadow) << 5)
            | (u32::from(state.cull_back_face) << 6);
        Ok((
            surface,
            [
                day,
                night,
                flags,
                state.texture_shift[0].to_bits(),
                state.texture_shift[1].to_bits(),
                state.night_blend.to_bits(),
                state.glow.to_bits(),
                u32::from_le_bytes([r, g, b, 0]),
                day_mask,
                night_mask,
            ],
        ))
    }
}

fn prepare(
    images: Vec<RawImageRgba8>,
    budget: u64,
    pinned: &[ImageId],
) -> Result<(Vec<TextureArray>, Vec<Layer>, Vec<u32>)> {
    let mut keep = vec![false; images.len()];
    for &ImageId(id) in pinned {
        *keep.get_mut(id).ok_or(Invalid("pinned image index"))? = true;
    }
    for image in &images {
        mips::validate(image)?;
    }
    let extents = images
        .iter()
        .map(|i| [i.width, i.height])
        .collect::<Vec<_>>();
    let mask_bytes: u64 = images
        .iter()
        .filter(|image| image.transparency == TransparencyClass::PartialCutout)
        .map(|image| 8 + 4 * (image.rgba.len() as u64).div_ceil(128))
        .sum();
    let (mut arrays, assignments) =
        groups::allocate_arrays(&extents, budget.saturating_sub(mask_bytes), &keep)?;
    let mut metadata = Vec::with_capacity(images.len());
    let mut masks = Vec::new();
    let mut jobs: Vec<Vec<RawImageRgba8>> = (0..arrays.len()).map(|_| Vec::new()).collect();
    for (image, group) in images.into_iter().zip(assignments) {
        let array = &mut arrays[group];
        // Zero means no texture. The low eleven bits of address-1
        // select one of up to 2048 layers in the chosen array.
        let address = 1 + ((group as u32) << 11) + array.layers;
        array.layers += 1;
        let class = image.transparency;
        let mask = if class == TransparencyClass::PartialCutout {
            let offset = masks.len() as u32 + 1;
            masks.extend([image.width, image.height]);
            masks.extend(image.rgba.chunks(32 * 4).map(|chunk| {
                chunk
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .fold(0u32, |bits, (i, pixel)| {
                        bits | (u32::from(pixel[3] >= 128) << i)
                    })
            }));
            offset
        } else {
            0
        };
        metadata.push(Layer {
            class,
            mask,
            address,
        });
        jobs[group].push(image);
    }
    // A large scene can contain billions of expanded texels. Assign each
    // size bucket its own worker with disjoint output, preserving stable
    // addresses and avoiding an extra copy of any mip chain.
    std::thread::scope(|scope| -> Result<()> {
        let mut workers = Vec::new();
        for (array, job) in arrays.iter_mut().zip(jobs) {
            if array.rgba.capacity() < 4 << 20 {
                fill_array(array, job)?;
                continue;
            }
            workers.push(
                std::thread::Builder::new()
                    .name("page-mips".into())
                    .spawn_scoped(scope, move || fill_array(array, job))
                    .map_err(|_| Invalid("starting texture worker"))?,
            );
        }
        for worker in workers {
            worker
                .join()
                .map_err(|_| Invalid("texture worker interrupted"))??;
        }
        Ok(())
    })?;
    Ok((arrays, metadata, masks))
}
fn fill_array(array: &mut TextureArray, job: Vec<RawImageRgba8>) -> Result<()> {
    for image in job {
        let class = image.transparency;
        for level in resident_levels(image, array.width, array.height)? {
            if class == TransparencyClass::Opaque {
                array.rgba.extend_from_slice(&level.rgba);
                continue;
            }
            for &[r, g, b, a] in level.rgba.as_chunks::<4>().0 {
                let premultiply = |v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
                array
                    .rgba
                    .extend([premultiply(r), premultiply(g), premultiply(b), a]);
            }
        }
    }
    Ok(())
}

// Select the highest native mip that fits. Generate the chain against the
// original coverage and RGB mask before dropping any levels. Reuse the
// filtered mip tail when an array needs no padding.
fn resident_levels(image: RawImageRgba8, width: u32, height: u32) -> Result<Vec<RawImageRgba8>> {
    let image = if image.width > width || image.height > height {
        let mut levels = mips::levels(image, Compression::Bc7)?;
        let index = levels
            .iter()
            .position(|level| level.width <= width && level.height <= height)
            .ok_or(Invalid("resident texture dimensions"))?;
        if levels[index].width == width && levels[index].height == height {
            return Ok(levels.split_off(index));
        }
        levels.swap_remove(index)
    } else {
        image
    };
    Ok(mips::levels(
        expand(image, width, height),
        Compression::Bc7,
    )?)
}

// Array layers require equal extents. Expand smaller images by replicating
// nearest texels without introducing new alpha values.
fn expand(image: RawImageRgba8, width: u32, height: u32) -> RawImageRgba8 {
    if [width, height] == [image.width, image.height] {
        return image;
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let sy = (2 * y + 1) * image.height / (2 * height);
        for x in 0..width {
            let sx = (2 * x + 1) * image.width / (2 * width);
            let index = (4 * (sy * image.width + sx)) as usize;
            rgba.extend_from_slice(&image.rgba[index..index + 4]);
        }
    }
    RawImageRgba8 {
        width,
        height,
        rgba,
        transparency: image.transparency,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_resident_mip_preserves_coverage_and_rejects_key_rgb() -> anyhow::Result<()> {
        let mut image = RawImageRgba8 {
            width: 4,
            height: 2,
            rgba: [255, 0, 255, 255, 0, 255, 0, 255].repeat(4),
            transparency: TransparencyClass::Opaque,
        };
        assert_eq!(image.apply_color_key([255, 0, 255])?, 4);
        let levels = resident_levels(image, 2, 1)?;
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].rgba, [0, 255, 0, 128].repeat(2));
        assert_eq!(levels[1].rgba, [0, 255, 0, 128]);
        Ok(())
    }

    #[test]
    fn exact_key_hidden_color_cannot_bleed_into_mips() -> anyhow::Result<()> {
        let mut image = RawImageRgba8 {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 255, 255, 255, 0, 254, 255],
            transparency: TransparencyClass::Opaque,
        };
        assert_eq!(image.apply_color_key([255, 0, 255])?, 1);
        let (arrays, layers, mask) = prepare(
            vec![
                image,
                RawImageRgba8 {
                    width: 1,
                    height: 1,
                    rgba: vec![0, 255, 0, 255],
                    transparency: TransparencyClass::Opaque,
                },
            ],
            1 << 20,
            &[],
        )?;
        assert_eq!(arrays.len(), 2);
        for array in &arrays {
            array.validate()?;
        }
        let by_id = |index: usize| &arrays[((layers[index].address - 1) >> 11) as usize].rgba;
        assert_eq!(mask, [2, 1, 2]);
        assert_eq!(
            &by_id(0)[..],
            &[0, 0, 0, 0, 255, 0, 254, 255, 128, 0, 127, 128]
        );
        assert_eq!(&by_id(1)[..], &[0, 255, 0, 255]);
        Ok(())
    }
}
