//! Native material array. OpenBveApi/Textures/Textures.Functions.cs:559–578
//! applies the exact RGB key before LibRender2/Textures/TextureManager.cs:792–814
//! uploads the level-zero image and generates mips. Keep keyed alpha intact
//! and store premultiplied color so hardware filtering never mixes hidden RGB.
use crate::{Draw, RenderError::Invalid, Surface, frame::Result, texture::mips};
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
    /// Microfacet width for traced and screen-space reflections.
    pub roughness: f32,
    pub finish: Finish,
    /// Legacy AddFace hides the reverse side. AddFace2 keeps both.
    pub cull_back_face: bool,
    pub glow: f32,
    pub(crate) glow_sheet: bool,
    pub emission: [u8; 3],
    pub unlit: bool,
    pub additive: bool,
    pub cross_fade: bool,
    pub no_shadow: bool,
}

/// Hints for modern lighting only. Do not change the texture, its sampling
/// flags, alpha test, source geometry or the original day/night blend.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Matte,
    Protected,
    Steel,
    Glass,
    Masonry,
    Fixture,
    Metal,
}
fn halo(m: &Material) -> bool {
    m.daytime.iter().chain(&m.nighttime).any(|s| {
        let name = s
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        [
            "glow",
            "halo",
            "lightbeam",
            "lightcone",
            "light_beam",
            "light_cone",
            "光暈",
            "光束",
        ]
        .iter()
        .any(|word| name.contains(word))
    }) || (m.glow_half_distance != 0 && (m.emissive_enabled || m.blend == BlendMode::Additive))
}

impl Finish {
    fn infer(m: &Material) -> Self {
        let name = m
            .daytime
            .as_deref()
            .or(m.nighttime.as_deref())
            .unwrap_or_default()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let has = |words: &[&str]| {
            name.split(|c: char| !c.is_alphabetic())
                .any(|word| words.contains(&word))
        };
        if halo(m)
            || m.transparent_color.is_some()
            || m.transparency_texture.is_some()
            || m.glow_half_distance != 0
            || has(&[
                "ats",
                "signal",
                "sign",
                "led",
                "timetable",
                "panel",
                "tims",
                "speedometer",
                "hmi",
                "decal",
                "lampred",
                "stop",
                "indicator",
                "screen",
            ])
        {
            return Self::Protected;
        }
        if (m.emissive_enabled && m.emissive[..3] != [0; 3] && m.blend != BlendMode::Additive)
            || has(&[
                "light",
                "lamp",
                "lights",
                "fluorescent",
                "luminaire",
                "照明",
                "燈",
            ]) && !has(&["wall", "base", "pole", "post", "box"])
        {
            return Self::Fixture;
        }
        if m.emissive_enabled
            || m.disable_lighting
            || m.blend == BlendMode::Additive
            || m.nighttime.is_some()
        {
            return Self::Protected;
        }
        if m.specular_enabled && m.specular != [0; 3] {
            return Self::Matte;
        }
        if has(&["iron", "railhead", "railtop", "railsteel", "レール", "鋼軌"])
            || matches!(name.split('.').next(), Some("rail" | "rails"))
        {
            return Self::Steel;
        }
        if has(&["glass", "window", "windows", "ガラス", "玻璃"]) {
            return Self::Glass;
        }
        if has(&[
            "steel",
            "metal",
            "chrome",
            "aluminium",
            "aluminum",
            "stainless",
        ]) {
            return Self::Metal;
        }
        if has(&[
            "concrete",
            "asphalt",
            "platform",
            "cement",
            "paving",
            "pavement",
            "tile",
            "tiles",
            "コンクリート",
            "月台",
        ]) {
            return Self::Masonry;
        }
        Self::Matte
    }
}

#[test]
fn legacy_finish_hints_respect_overlays_and_authored_materials() {
    for (name, expected) in [
        ("Rail/iron_dark.bmp", Finish::Steel),
        ("Rail/rail_fst_base_dark.bmp", Finish::Matte),
        ("light_wall.bmp", Finish::Matte),
        ("light1.bmp", Finish::Fixture),
        ("signal_light.bmp", Finish::Protected),
        ("panel_glass.png", Finish::Protected),
        ("glass2.bmp", Finish::Glass),
        ("platform.dds", Finish::Masonry),
        ("railway.png", Finish::Matte),
    ] {
        let mut m = Material {
            daytime: Some(name.into()),
            ..Default::default()
        };
        assert_eq!(Finish::infer(&m), expected);
        m.transparent_color = Some([0, 0, 255]);
        assert_eq!(Finish::infer(&m), Finish::Protected);
    }
}

impl MaterialState {
    // Legacy B3D and CSV have no PBR channels. Keep matte textures diffuse,
    // with a conservative fallback for identified glass and bare metal.
    fn surface_roughness(m: &Material) -> f32 {
        if m.disable_lighting || m.blend == BlendMode::Additive || m.emissive_enabled {
            return 1.;
        }
        if m.specular_enabled && m.specular != [0; 3] {
            if let Some(power) = m
                .properties
                .iter()
                .find(|(key, _)| key == "specular_power")
                .and_then(|(_, v)| v.parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.)
            {
                return (2. / (power + 2.)).sqrt().clamp(0.06, 1.);
            }
            return 0.32;
        }
        let name = m
            .daytime
            .as_deref()
            .unwrap_or_default()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default();
        for token in name.split(|ch: char| !ch.is_alphabetic()) {
            if token.eq_ignore_ascii_case("glass")
                || token.eq_ignore_ascii_case("window")
                || token.eq_ignore_ascii_case("windows")
            {
                return 0.14;
            }
            if token.eq_ignore_ascii_case("iron")
                || token.eq_ignore_ascii_case("steel")
                || token.eq_ignore_ascii_case("chrome")
            {
                return 0.32;
            }
        }
        1.
    }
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
            roughness: Self::surface_roughness(material),
            finish: Finish::infer(material),
            // Signed half-distance encodes the exponent in Glow.GetDistanceFactor.
            cull_back_face: false,
            glow_sheet: halo(material),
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

#[derive(Debug, Clone, Copy)]
pub struct Residency {
    pub native: [u32; 2],
    pub extent: [u32; 2],
    pub first_mip: u32,
    pub levels: u32,
    pub alpha: TransparencyClass,
}

struct Layer {
    residency: Residency,
    reflection: u32,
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

/// Resident material arrays and pipeline parked off-screen for an instant page swap.
pub struct ParkedMaterials<D: Device>(pub(crate) Materials<D>);

pub(crate) const MATERIAL_WORDS: usize = 10;

/// Leave memory for the active and incoming pages, geometry, acceleration
/// structures, composition and history. UMA drivers may report zero VRAM.
pub fn default_texture_budget(vram_bytes: u64) -> u64 {
    if vram_bytes == 0 {
        512 << 20
    } else {
        // Scale the paired-page allowance from 4 GiB at 12 GiB VRAM to
        // 8 GiB at 16 GiB, leaving at least half the card for other allocations.
        let surplus = vram_bytes.saturating_sub(12 << 30);
        (vram_bytes / 3 + (2 * surplus.min(4 << 30)).div_ceil(3)).clamp(64 << 20, 8 << 30)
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

pub(crate) fn material_shader_source(count: usize) -> String {
    let lookup = groups::lookup_shader(count);
    [
        crate::texture::SAMPLE_WGSL,
        include_str!("material.wgsl"),
        &lookup,
        include_str!("raster.wgsl"),
    ]
    .join("\n")
}

impl PreparedTextures {
    pub fn residency(&self) -> Vec<Residency> {
        self.layers.iter().map(|l| l.residency).collect()
    }
    pub fn compile_for<D: Device>(&self) -> Result<()> {
        Ok(D::compile_material(&self.program)?)
    }
    pub fn new(images: Vec<RawImageRgba8>, budget_bytes: u64, pinned: &[ImageId]) -> Result<Self> {
        Self::with_target(images, budget_bytes, budget_bytes, pinned)
    }
    /// Aim to share the texture pool with an adjacent page. The hard
    /// ceiling remains available if full-resolution instruments require it.
    pub fn with_target(
        images: Vec<RawImageRgba8>,
        target: u64,
        budget: u64,
        pinned: &[ImageId],
    ) -> Result<Self> {
        Self::prioritized(images, target, budget, pinned, &[])
    }
    pub fn prioritized(
        images: Vec<RawImageRgba8>,
        target: u64,
        budget: u64,
        pinned: &[ImageId],
        detail: &[ImageId],
    ) -> Result<Self> {
        Self::prioritized_with_focus(images, target, budget, pinned, &[], detail)
    }
    pub fn prioritized_with_focus(
        images: Vec<RawImageRgba8>,
        target: u64,
        budget: u64,
        pinned: &[ImageId],
        focus: &[ImageId],
        detail: &[ImageId],
    ) -> Result<Self> {
        Self::prioritized_with_focus_mode(images, target, budget, pinned, focus, detail, false)
    }
    pub fn prioritized_with_focus_mode(
        images: Vec<RawImageRgba8>,
        target: u64,
        budget: u64,
        pinned: &[ImageId],
        focus: &[ImageId],
        detail: &[ImageId],
        foreground: bool,
    ) -> Result<Self> {
        let (arrays, layers, masks) = prepare_ranked(
            images,
            target.min(budget),
            budget,
            pinned,
            focus,
            detail,
            foreground,
        )?;
        let source = material_shader_source(arrays.len());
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
    /// Extract completed materials so the caller can park a resident page off-screen.
    pub fn into_parked(self) -> Result<ParkedMaterials<D>> {
        self.finish().map(ParkedMaterials)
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
        let reflection = if state.night_blend >= 0.5 {
            night.or(day)
        } else {
            day.or(night)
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
            | (u32::from(state.cull_back_face) << 6)
            | reflection
                .and_then(|id| self.layers.get(id.0))
                .map_or(0, |layer| layer.reflection << 8);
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

#[cfg(test)]
fn prepare(
    images: Vec<RawImageRgba8>,
    target: u64,
    budget: u64,
    pinned: &[ImageId],
) -> Result<(Vec<TextureArray>, Vec<Layer>, Vec<u32>)> {
    prepare_ranked(images, target, budget, pinned, &[], &[], false)
}
fn prepare_ranked(
    images: Vec<RawImageRgba8>,
    target: u64,
    budget: u64,
    pinned: &[ImageId],
    focus: &[ImageId],
    detail: &[ImageId],
    foreground: bool,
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
    // The ray-query pipeline has no raster texture descriptors. Bind small
    // filtered colour tiles alongside the binary coverage masks. Never
    // displace pinned images or cause a budget failure for this cache.
    let tile_bytes = images
        .iter()
        .filter(|im| im.width >= 16 && im.height >= 16)
        .count() as u64
        * 1024;
    let mut hero = vec![false; images.len()];
    for &ImageId(id) in focus {
        *hero.get_mut(id).ok_or(Invalid("focus image index"))? = true;
    }
    let mut priority = vec![false; images.len()];
    for &ImageId(id) in detail {
        *priority.get_mut(id).ok_or(Invalid("detail image index"))? = true;
    }
    let allocate = |limit: u64| {
        let available = limit.saturating_sub(mask_bytes);
        if tile_bytes <= limit / 128
            && let Ok(layout) = groups::allocate_ranked(
                &extents,
                available.saturating_sub(tile_bytes),
                &keep,
                &hero,
                &priority,
            )
        {
            return Ok((layout, true));
        }
        groups::allocate_ranked(&extents, available, &keep, &hero, &priority)
            .map(|layout| (layout, false))
    };
    let ((mut arrays, assignments), tiles) = match allocate(target) {
        Err(crate::RenderError::MaterialBudget { .. }) if target < budget => allocate(budget)?,
        result => result?,
    };
    let mut metadata = Vec::with_capacity(images.len());
    let mut masks = Vec::new();
    let mut colors = Vec::new();
    let mut jobs: Vec<Vec<RawImageRgba8>> = (0..arrays.len()).map(|_| Vec::new()).collect();
    for (image, group) in images.into_iter().zip(assignments) {
        let array = &mut arrays[group];
        // Zero means no texture. The low eleven bits of address-1
        // select one of up to 2048 layers in the chosen array.
        let address = 1 + ((group as u32) << 11) + array.layers;
        array.layers += 1;
        let class = image.transparency;
        let reflection = if tiles && image.width >= 16 && image.height >= 16 {
            let id = colors.len() / 256 + 1;
            reflection_tile(&image, &mut colors);
            id as u32
        } else {
            0
        };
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
        let mut first_mip = 0;
        if image.width > array.width && image.height > array.height {
            while (image.width >> first_mip) > array.width
                || (image.height >> first_mip) > array.height
            {
                first_mip += 1;
            }
        }
        metadata.push(Layer {
            residency: Residency {
                native: [image.width, image.height],
                extent: [array.width, array.height],
                first_mip,
                levels: array.mip_levels,
                alpha: class,
            },
            reflection,
            class,
            mask,
            address,
        });
        jobs[group].push(image);
    }
    // A large scene can contain billions of expanded texels, often concentrated
    // in one or two large arrays. Pre-size each array and distribute individual
    // layers across all workers (largest first) with disjoint output slices so
    // no single big array bottlenecks mip preparation on one core.
    let mut tasks: Vec<(u32, u32, RawImageRgba8, &mut [u8])> = Vec::with_capacity(metadata.len());
    for (array, job) in arrays.iter_mut().zip(jobs) {
        if job.is_empty() {
            continue;
        }
        let layer_bytes: usize = (0..array.mip_levels)
            .map(|level| {
                ((array.width >> level).max(1) as usize)
                    * ((array.height >> level).max(1) as usize)
                    * 4
            })
            .sum();
        let total = layer_bytes
            .checked_mul(job.len())
            .ok_or(Invalid("texture array allocation"))?;
        // Use alloc_zeroed (OS demand-zeroed virtual pages) instead of
        // single-threaded Vec::resize so page faults execute in parallel across
        // the mip worker threads when filling each layer slice.
        array.rgba = vec![0; total];
        let (width, height) = (array.width, array.height);
        for (image, dst) in job
            .into_iter()
            .zip(array.rgba.chunks_exact_mut(layer_bytes))
        {
            tasks.push((width, height, image, dst));
        }
    }
    tasks.sort_unstable_by(|a, b| {
        b.3.len()
            .max(b.2.rgba.len())
            .cmp(&a.3.len().max(a.2.rgba.len()))
    });
    std::thread::scope(|scope| -> Result<()> {
        let count = if foreground {
            openbve_rhi::hardware::loading_workers()
        } else {
            openbve_rhi::hardware::workers()
        }
        .max(1);
        let mut batches: Vec<Vec<_>> = (0..count).map(|_| Vec::new()).collect();
        let mut loads = vec![0u64; count];
        for task in tasks {
            let weight = task.3.len().max(task.2.rgba.len()) as u64;
            let bin = loads
                .iter()
                .enumerate()
                .min_by_key(|(_, load)| **load)
                .map_or(0, |(i, _)| i);
            loads[bin] = loads[bin].saturating_add(weight);
            batches[bin].push(task);
        }
        let mut workers = Vec::new();
        for batch in batches.into_iter().filter(|b| !b.is_empty()) {
            workers.push(
                std::thread::Builder::new()
                    .name("page-mips".into())
                    .spawn_scoped(scope, move || {
                        if !foreground {
                            openbve_rhi::hardware::background();
                        }
                        batch
                            .into_iter()
                            .try_for_each(|(w, h, image, dst)| fill_layer(w, h, image, dst))
                    })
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
    if !colors.is_empty() {
        for layer in &mut metadata {
            if layer.mask != 0 {
                layer.mask += colors.len() as u32;
            }
        }
        colors.extend(masks);
        masks = colors;
    }
    Ok((arrays, metadata, masks))
}

fn reflection_tile(image: &RawImageRgba8, output: &mut Vec<u32>) {
    let w = image.width as usize;
    let h = image.height as usize;
    for y in 0..16 {
        for x in 0..16 {
            let mut rgb = [0u32; 3];
            let mut weight = 0;
            for j in [1, 3, 5, 7] {
                let row = ((8 * y + j) * h / 128) * w;
                for i in [1, 3, 5, 7] {
                    let p = (row + (8 * x + i) * w / 128) * 4;
                    let a = u32::from(image.rgba[p + 3]);
                    weight += a;
                    for (c, v) in rgb.iter_mut().enumerate() {
                        *v += u32::from(image.rgba[p + c]) * a;
                    }
                }
            }
            let [r, g, b] = rgb.map(|v| (v / weight.max(1)) as u8);
            output.push(u32::from_le_bytes([r, g, b, 0]));
        }
    }
}
fn fill_layer(width: u32, height: u32, image: RawImageRgba8, dst: &mut [u8]) -> Result<()> {
    let class = image.transparency;
    let mut offset = 0usize;
    for mut level in resident_levels(image, width, height)? {
        if class != TransparencyClass::Opaque {
            // The filtered levels are now private to this worker. Scale
            // contiguous pixels in place, then copy into the reserved layer slice.
            for [r, g, b, a] in level.rgba.as_chunks_mut::<4>().0 {
                let premultiply = |v| ((u16::from(v) * u16::from(*a) + 127) / 255) as u8;
                *r = premultiply(*r);
                *g = premultiply(*g);
                *b = premultiply(*b);
            }
        }
        let end = offset + level.rgba.len();
        let slice = dst
            .get_mut(offset..end)
            .ok_or(Invalid("texture array layer overflow"))?;
        slice.copy_from_slice(&level.rgba);
        offset = end;
    }
    if offset != dst.len() {
        return Err(Invalid("incomplete texture array layer"));
    }
    Ok(())
}

// LibRender2/Textures/TextureManager.cs:792–814 keeps the original
// dimensions before mip generation. A budgeted layer may constrain a
// single axis, for example a train-side panorama in a short array.
fn resident_levels(image: RawImageRgba8, width: u32, height: u32) -> Result<Vec<RawImageRgba8>> {
    let image = if (image.width > width) != (image.height > height) {
        mips::fit_layer(&image, width, height)?
    } else if image.width > width {
        let mut levels = mips::rgba_levels(image)?;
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
    Ok(mips::rgba_levels(expand(image, width, height))?)
}

// Array layers require equal extents. Expand smaller images by replicating
// nearest texels without introducing new alpha values.
fn expand(image: RawImageRgba8, width: u32, height: u32) -> RawImageRgba8 {
    if [width, height] == [image.width, image.height] {
        return image;
    }
    let stride = width as usize * 4;
    let mut rgba = Vec::with_capacity(stride * height as usize);
    // The source column indices are identical for every row. Reuse an
    // expanded scanline when the next output row addresses the same one.
    let columns = (width != image.width).then(|| {
        (0..width)
            .map(|x| ((2 * x + 1) * image.width / (2 * width)) as usize)
            .collect::<Vec<_>>()
    });
    let mut previous = None;
    for y in 0..height {
        let sy = (2 * y + 1) * image.height / (2 * height);
        if previous == Some(sy) {
            rgba.extend_from_within(rgba.len() - stride..);
            continue;
        }
        previous = Some(sy);
        let offset = (4 * sy * image.width) as usize;
        let src = &image.rgba[offset..offset + image.width as usize * 4];
        if let Some(columns) = &columns {
            let pixels = src.as_chunks::<4>().0;
            for &index in columns {
                rgba.extend_from_slice(&pixels[index]);
            }
        } else {
            rgba.extend_from_slice(src);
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
    fn automatic_texture_pool_leaves_space_for_both_pages() {
        assert_eq!(default_texture_budget(0), 512 << 20);
        assert_eq!(default_texture_budget(6 << 30), 2 << 30);
        assert_eq!(default_texture_budget(12 << 30), 4 << 30);
        assert_eq!(default_texture_budget(16 << 30), 8 << 30);
        assert_eq!(default_texture_budget(24 << 30), 8 << 30);
    }

    #[test]
    fn prefer_print_until_the_page_budget_is_exhausted() -> Result<()> {
        let sheet = RawImageRgba8 {
            width: 256,
            height: 256,
            rgba: [115, 91, 25, 255].repeat(256 * 256),
            transparency: TransparencyClass::Opaque,
        };
        for (limit, full) in [(1 << 19, true), (1 << 17, false)] {
            let (_, layers, _) = prepare_ranked(
                vec![sheet.clone()],
                limit,
                limit,
                &[],
                &[],
                &[ImageId(0)],
                false,
            )?;
            assert_eq!(layers[0].residency.first_mip == 0, full);
        }
        Ok(())
    }

    #[test]
    fn glow_overlay_is_not_a_second_lamp() {
        let mut m = Material {
            daytime: Some("fixture/lightglow.png".into()),
            emissive_enabled: true,
            emissive: [255; 4],
            ..Default::default()
        };
        assert!(halo(&m));
        assert_eq!(Finish::infer(&m), Finish::Protected);
        m.daytime = Some("fixture/light.bmp".into());
        assert!(!halo(&m));
        assert_eq!(Finish::infer(&m), Finish::Fixture);
    }

    #[test]
    fn pinned_cab_base_survives_page_pressure_byte_for_byte() -> Result<()> {
        let image = RawImageRgba8 {
            width: 22,
            height: 480,
            rgba: (0..22 * 480)
                .flat_map(|p| [p as u8, (p / 22) as u8, 19, 255])
                .collect(),
            transparency: TransparencyClass::Opaque,
        };
        let (arrays, _, _) = prepare(vec![image.clone()], 4096, 65536, &[ImageId(0)])?;
        assert_eq!([arrays[0].width, arrays[0].height], [22, 480]);
        assert_eq!(arrays[0].rgba[..image.rgba.len()], image.rgba);
        Ok(())
    }
    #[test]
    fn full_budget_retry_preserves_reflections_for_pinned_windows() -> Result<()> {
        let image = RawImageRgba8 {
            width: 256,
            height: 256,
            rgba: [35, 79, 221, 255].repeat(256 * 256),
            transparency: TransparencyClass::Opaque,
        };
        let (_, layers, colors) = prepare(vec![image], 1 << 17, 1 << 19, &[ImageId(0)])?;
        assert_eq!(layers[0].reflection, 1);
        assert_eq!(colors[0].to_le_bytes(), [35, 79, 221, 0]);
        let windows = Material {
            daytime: Some("cab\\Windows32.png".into()),
            ..Default::default()
        };
        assert!(MaterialState::surface_roughness(&windows) < 0.45);
        Ok(())
    }

    #[test]
    fn scanline_expansion_preserves_nearest_texels_and_keyed_alpha() {
        let source = RawImageRgba8 {
            width: 3,
            height: 2,
            rgba: (0..6)
                .flat_map(|i| [i, 1, 2, if i % 2 == 0 { 0 } else { 255 }])
                .collect(),
            transparency: TransparencyClass::PartialCutout,
        };
        for [w, h] in [[3, 7], [7, 2], [9, 11], [8, 8]] {
            let result = expand(source.clone(), w, h);
            assert_eq!(result.transparency, source.transparency);
            assert_eq!(result.rgba.len(), (w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let sx = (2 * x + 1) * source.width / (2 * w);
                    let sy = (2 * y + 1) * source.height / (2 * h);
                    let src = (4 * (sy * source.width + sx)) as usize;
                    let dst = (4 * (y * w + x)) as usize;
                    assert_eq!(result.rgba[dst..dst + 4], source.rgba[src..src + 4]);
                }
            }
        }
    }

    #[test]
    fn narrow_array_dimension_keeps_strokes_on_the_other_axis() -> Result<()> {
        // A wide train-side sign can fit at full width but be constrained
        // by the height of its texture array. Keep single-column strokes.
        let gold = [240, 180, 0, 255];
        let blue = [0, 32, 80, 255];
        let row = [gold, blue].concat();
        let horizontal = RawImageRgba8 {
            width: 2,
            height: 3,
            rgba: row.repeat(3),
            transparency: TransparencyClass::Opaque,
        };
        let vertical = RawImageRgba8 {
            width: 3,
            height: 2,
            rgba: [gold.repeat(3), blue.repeat(3)].concat(),
            transparency: TransparencyClass::Opaque,
        };
        assert_eq!(resident_levels(horizontal, 2, 1)?[0].rgba, row);
        assert_eq!(resident_levels(vertical, 1, 2)?[0].rgba, row);
        Ok(())
    }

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

    #[cfg(windows)]
    #[test]
    fn dx11_sixteen_array_material_shader_caches_across_pages() -> anyhow::Result<()> {
        let make = || {
            let images = (0..16)
                .map(|i| RawImageRgba8 {
                    width: 1 << (i / 4 + 1),
                    height: 1 << (i % 4 + 1),
                    rgba: vec![255; 4 << (i / 4 + i % 4 + 2)],
                    transparency: TransparencyClass::Opaque,
                })
                .collect();
            PreparedTextures::new(images, 1 << 28, &[])
        };
        let first = make()?;
        assert_eq!(first.uploads(), 16);
        let t0 = std::time::Instant::now();
        first.compile_for::<openbve_rhi::dx11::Dx11Device>()?;
        let cold = t0.elapsed();
        let second = make()?;
        assert_eq!(second.uploads(), 16);
        let t1 = std::time::Instant::now();
        second.compile_for::<openbve_rhi::dx11::Dx11Device>()?;
        let warm = t1.elapsed();
        eprintln!(
            "DX11 16-array material shader: cold={:.2} ms warm={:.2} ms",
            cold.as_secs_f64() * 1000.,
            warm.as_secs_f64() * 1000.
        );
        assert!(
            warm < std::time::Duration::from_millis(50),
            "cached material compile took {warm:?}"
        );
        Ok(())
    }
}
