//! Decode textures at native size into top-left, row-major RGBA8.
//!
//! The signature-first dispatch and exact RGB comparison adapt Studio's
//! `crates/bve-formats/src/texture.rs`. The following C# sources determine
//! channel expansion, color-key treatment, and transparency classification.
//! - `reference/OpenBVE-master/source/Plugins/Texture.BmpGifJpegPngTiff/Plugin.Parser.cs`
//! - `reference/OpenBVE-master/source/Plugins/Texture.BmpGifJpegPngTiff/BMP/BmpDecoder.cs`
//! - `reference/OpenBVE-master/source/Plugins/Texture.BmpGifJpegPngTiff/GIF/GifDecoder.cs`
//! - `reference/OpenBVE-master/source/Plugins/Texture.BmpGifJpegPngTiff/PNG/PngDecoder.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Textures/Textures.Functions.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Textures/Textures.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Textures/Textures.TransparencyType.cs`
//! - `reference/OpenBVE-master/source/Plugins/Texture.Ace/Plugin.Parser.cs`
//! - `reference/OpenBVE-master/source/OpenBVE/System/Options.cs` (native PNG by default)
//! - `reference/OpenBVE-master/source/Plugins/Object.LokSim/ObjectParser.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Objects/Helpers/MeshBuilder.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Graphics/Colors.Color24.cs`
//!
//! The image crate supplies standard codecs. The legacy RGBA key fill also
//! applies to expanded BMPs, including paletted and 24-bit sources. The key
//! must be applied before any filtering, color conversion or mip generation.

mod ace;
mod bmp;

use crate::common::{FormatError, RawImageRgba8, TransparencyClass};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::gif::GifDecoder,
};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};

// Same ceiling as image::Limits::default(), also enforced on the final
// expanded RGBA image and ACE decompression.
const MAX_BYTES: usize = 512 * 1024 * 1024;

fn rgba_len(width: u32, height: u32) -> Result<usize, FormatError> {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|n| (1..=MAX_BYTES).contains(n))
        .ok_or_else(|| {
            FormatError::Invalid(format!(
                "texture size {width}x{height} is empty or exceeds 512 MiB"
            ))
        })
}

fn classify(rgba: &[u8]) -> TransparencyClass {
    let mut class = TransparencyClass::Opaque;
    for alpha in rgba.iter().skip(3).step_by(4) {
        match alpha {
            255 => (),
            0 => class = TransparencyClass::PartialCutout,
            _ => return TransparencyClass::SmoothAlpha,
        }
    }
    class
}

#[derive(Clone, Copy)]
enum SourceLayout {
    // RGBAlpha starts with neutral gray then propagates the previous
    // output color, even across a scanline boundary.
    Rgba,
    // The RGB branch of ApplyTransparentColor clears all four channels.
    Rgb,
    // Indexed GIFs change only palette alpha.
    Palette,
}

fn key_pixels(rgba: &mut [u8], key: [u8; 3], fill: SourceLayout) -> usize {
    let mut previous = [128; 3];
    let mut count = 0;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        if pixel[..3] == key {
            match fill {
                SourceLayout::Rgba => pixel[..3].copy_from_slice(&previous),
                SourceLayout::Rgb => pixel[..3].fill(0),
                SourceLayout::Palette => (),
            }
            pixel[3] = 0;
            count += 1;
        }
        previous.copy_from_slice(&pixel[..3]);
    }
    count
}

impl RawImageRgba8 {
    /// Distinguishes the C# Transparent case within the binary cutout class.
    pub fn is_fully_transparent(&self) -> bool {
        !self.rgba.is_empty() && self.rgba.iter().skip(3).step_by(4).all(|a| *a == 0)
    }

    /// Apply the C# RGBAlpha rule once to an already expanded RGBA image.
    /// Prefer passing the key to the decoder when the source layout is known.
    pub fn apply_color_key(&mut self, key: [u8; 3]) -> Result<usize, FormatError> {
        if self.rgba.len() != rgba_len(self.width, self.height)? {
            return Err(FormatError::Invalid("invalid RGBA buffer length".into()));
        }
        let matched = key_pixels(&mut self.rgba, key, SourceLayout::Rgba);
        self.transparency = classify(&self.rgba);
        Ok(matched)
    }
}

fn finish(
    width: u32,
    height: u32,
    mut rgba: Vec<u8>,
    key: Option<[u8; 3]>,
    fill: SourceLayout,
) -> Result<RawImageRgba8, FormatError> {
    if rgba.len() != rgba_len(width, height)? {
        return Err(FormatError::Invalid("invalid RGBA buffer length".into()));
    }
    if let Some(color) = key {
        key_pixels(&mut rgba, color, fill);
    }
    let transparency = classify(&rgba);
    Ok(RawImageRgba8 {
        width,
        height,
        rgba,
        transparency,
    })
}

fn image_error(e: image::ImageError) -> FormatError {
    match e {
        image::ImageError::Unsupported(reason) => FormatError::Unsupported(reason.to_string()),
        _ => FormatError::Invalid(e.to_string()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GifFrame {
    pub image: RawImageRgba8,
    pub delay: Duration,
}

/// Decode every composited GIF frame lazily, keeping its original delay.
/// The decoder handles frame disposal before the RGB key is applied.
pub fn decode_gif_frames(
    bytes: &[u8],
    key: Option<[u8; 3]>,
) -> Result<impl Iterator<Item = Result<GifFrame, FormatError>> + '_, FormatError> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(image_error)?;
    // GifDecoder::new defaults to unlimited allocations. Bound intermediate
    // frames as well as the logical screen that the caller receives.
    decoder
        .set_limits(image::Limits::default())
        .map_err(image_error)?;
    let (w, h) = decoder.dimensions();
    rgba_len(w, h)?;
    Ok(decoder.into_frames().map(move |frame| {
        let frame = frame.map_err(image_error)?;
        let (ms, denominator) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(ms) / u64::from(denominator));
        let image = finish(
            w,
            h,
            frame.into_buffer().into_raw(),
            key,
            SourceLayout::Palette,
        )?;
        Ok(GifFrame { image, delay })
    }))
}

/// Decode a still texture by signature. GIFs yield the first frame here.
/// Use [`decode_gif_frames`] when the caller needs animation.
pub fn decode_texture(bytes: &[u8], key: Option<[u8; 3]>) -> Result<RawImageRgba8, FormatError> {
    decode_with_layout(bytes, key).map(|(image, _)| image)
}

/// Decode a LokSim `TransTexture` mask and its still image. ApplyParameters
/// prioritizes a matching-size mask over a color key. Wrong-size masks leave
/// the key active. The original channel layout determines mask interpretation.
/// For RGB sources with an RGBA mask the C# branch indexes beyond the
/// three-byte source. Here the implicit source alpha is 255.
pub fn decode_texture_with_mask(
    bytes: &[u8],
    mask_bytes: &[u8],
    fallback_key: Option<[u8; 3]>,
) -> Result<RawImageRgba8, FormatError> {
    let (mut image, layout) = decode_with_layout(bytes, None)?;
    let (mask, mask_layout) = decode_with_layout(mask_bytes, None)?;
    if (image.width, image.height) != (mask.width, mask.height) {
        if let Some(key) = fallback_key {
            key_pixels(&mut image.rgba, key, layout);
        }
    } else {
        for (i, (source, overlay)) in image
            .rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.rgba.as_chunks::<4>().0)
            .enumerate()
        {
            let [r, g, b, a] = *overlay;
            // ApplyTransparentTexture handles the first RGBA pixel separately.
            // For subsequent RGB mask pixels, GetBrightness works in float.
            source[3] = if i == 0 && !matches!(layout, SourceLayout::Rgb) {
                ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8
            } else if matches!(mask_layout, SourceLayout::Rgb) {
                let low = f32::from(r.min(g).min(b)) / 255.;
                let high = f32::from(r.max(g).max(b)) / 255.;
                (255. * ((high + low) * 0.5)) as u8
            } else {
                source[3].min(a)
            };
        }
    }
    image.transparency = classify(&image.rgba);
    Ok(image)
}

fn decode_with_layout(
    bytes: &[u8],
    key: Option<[u8; 3]>,
) -> Result<(RawImageRgba8, SourceLayout), FormatError> {
    if bytes.starts_with(b"SIMISA") {
        return ace::decode(bytes, key);
    }
    let format = image::guess_format(bytes).map_err(image_error)?;
    if format == ImageFormat::Gif {
        return decode_gif_frames(bytes, key)?
            .next()
            .ok_or_else(|| FormatError::Invalid("GIF contains no frames".into()))?
            .map(|frame| (frame.image, SourceLayout::Palette));
    }
    let normalized = if format == ImageFormat::Bmp {
        bmp::normalize_palette(bytes)
    } else {
        None
    };
    let bytes = normalized.as_deref().unwrap_or(bytes);
    let decoder = ImageReader::with_format(Cursor::new(bytes), format)
        .into_decoder()
        .map_err(image_error)?;
    let (width, height) = decoder.dimensions();
    rgba_len(width, height)?;
    if decoder.total_bytes() > MAX_BYTES as u64 {
        return Err(FormatError::Invalid("source pixels exceed 512 MiB".into()));
    }
    // PNG IHDR color type 0 and 2 stay gray/RGB. Paletted and gray+alpha
    // data expand to RGBA. JPEG and TIFF always take the GDI RGBA path.
    let layout = if format == ImageFormat::Png && matches!(bytes.get(25), Some(0 | 2)) {
        SourceLayout::Rgb
    } else {
        SourceLayout::Rgba
    };
    let mut rgba = match DynamicImage::from_decoder(decoder).map_err(image_error)? {
        DynamicImage::ImageRgba16(samples) if format == ImageFormat::Png => samples
            .into_raw()
            .into_iter()
            .map(|sample| (sample >> 8) as u8)
            .collect(),
        image => image.into_rgba8().into_raw(),
    };
    if format == ImageFormat::Bmp {
        // BmpDecoder treats the extra byte in a 32-bit bitmap as padding.
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
    }
    Ok((finish(width, height, rgba, key, layout)?, layout))
}

fn read_payload(path: &Path) -> Result<Vec<u8>, FormatError> {
    let mut bytes = Vec::new();
    let io = |source| FormatError::io(path, source);
    File::open(path)
        .map_err(io)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_BYTES {
        return Err(FormatError::Invalid(format!(
            "{}: encoded texture exceeds 512 MiB",
            path.display()
        )));
    }
    Ok(bytes)
}

/// Load a still texture from disk. Codec errors carry the originating path.
pub fn load_texture(path: &Path, key: Option<[u8; 3]>) -> Result<RawImageRgba8, FormatError> {
    decode_texture(&read_payload(path)?, key).map_err(|error| match error {
        FormatError::Unsupported(reason) => {
            FormatError::Unsupported(format!("{}: {reason}", path.display()))
        }
        _ => FormatError::Invalid(format!("{}: {error}", path.display())),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureSlot {
    Daytime,
    Nighttime,
    LightMap,
}

fn resolved(name: &str) -> Result<&Path, FormatError> {
    let path = Path::new(name);
    if !path.is_absolute() {
        return Err(FormatError::Path {
            path: path.to_owned(),
            message: "unresolved material path, load the mesh with read_mesh or resolve against its asset directory".into(),
        });
    }
    Ok(path)
}

impl crate::Material {
    /// Decode a resolved material channel from disk, using MeshBuilder.Apply's
    /// shared day/night parameters. A missing slot differs from a missing file.
    /// Text overlays remain separate from the source texture.
    pub fn load_texture(&self, slot: TextureSlot) -> Result<Option<RawImageRgba8>, FormatError> {
        let name = match slot {
            TextureSlot::Daytime => &self.daytime,
            TextureSlot::Nighttime => &self.nighttime,
            TextureSlot::LightMap => &self.lightmap,
        };
        let Some(name) = name else { return Ok(None) };
        let path = resolved(name)?;
        if slot == TextureSlot::LightMap {
            return load_texture(path, Some([255; 3])).map(Some);
        }
        let is_bmp = self
            .daytime
            .as_deref()
            .and_then(|p| Path::new(p).extension())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bmp"));
        let key = self
            .transparent_color
            .filter(|_| !self.transparent_bmp_only || is_bmp);
        if let Some(mask) = &self.transparency_texture {
            let source = read_payload(path)?;
            let alpha = read_payload(resolved(mask)?)?;
            decode_texture_with_mask(&source, &alpha, key)
                .map(Some)
                .map_err(|e| {
                    FormatError::Invalid(format!("{} with mask {mask}: {e}", path.display()))
                })
        } else {
            load_texture(path, key).map(Some)
        }
    }
}
