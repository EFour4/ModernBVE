//! Numerical goldens from fixtures/texture/generate-texture.ps1, compiled from
//! Plugins/Texture.Ace/Plugin.Parser.cs and OpenBveApi/Textures/Textures.Functions.cs.
//! Format and pixel tests adapt Studio's bve-formats/tests/texture.rs.

#![forbid(unsafe_code)]

use image::{
    Delay, DynamicImage, Frame, ImageFormat, RgbImage, RgbaImage, codecs::gif::GifEncoder,
};
use openbve_formats::{
    common::{FormatError, TransparencyClass},
    texture::{decode_gif_frames, decode_texture, decode_texture_with_mask, load_texture},
};
use std::{error::Error, fs, io::Cursor, path::Path, time::Duration};

type Test = Result<(), Box<dyn Error>>;
const BLUE: [u8; 3] = [0, 0, 255];

fn golden() -> std::io::Result<String> {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/texture/pixels.txt"),
    )
}

fn unhex(s: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    assert!(s.is_ascii() && s.len().is_multiple_of(2));
    Ok((0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()?)
}

// The C# BMP decoder expands each index to an opaque RGBA pixel, irrespective
// of the reserved palette byte. Rows are bottom-up with a four-byte stride.
fn bitmap(bits: u16) -> Vec<u8> {
    let count = if bits <= 8 { 1_u32 << bits } else { 0 };
    let offset = 54 + 4 * count;
    let stride = u32::from(bits).next_multiple_of(4);
    let mut bytes = Vec::from(*b"BM");
    for n in [offset + 2 * stride, 0, offset, 40, 8, 2] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend(1_u16.to_le_bytes());
    bytes.extend(bits.to_le_bytes());
    for n in [0, 2 * stride, 0, 0, count, 0] {
        bytes.extend(n.to_le_bytes());
    }
    if count > 0 {
        bytes.extend([255, 0, 0, 0, 0, 0, 255, 0]);
        bytes.resize(offset as usize, 0);
    }
    for mask in [0b0111_0101_u8, 0b0010_1111] {
        let mut row = vec![0; stride as usize];
        let bpp = usize::from(bits);
        for x in 0..8 {
            let red = (mask >> (7 - x)) & 1;
            if bits <= 8 {
                row[x * bpp / 8] |= red << (8 - bpp - x * bpp % 8);
            } else {
                let i = x * (bpp / 8);
                row[i..i + 3].copy_from_slice(&[255 * (1 - red), 0, 255 * red]);
            }
        }
        bytes.extend(row);
    }
    bytes
}

#[test]
fn paletted_and_truecolor_blue_decals_match_compiled_csharp() -> Test {
    let oracle = golden()?;
    let expected = unhex(oracle.lines().nth(1).ok_or("missing key golden")?)?;
    for bpp in [1, 2, 4, 8, 24, 32] {
        let bytes = bitmap(bpp);
        let unkeyed = decode_texture(&bytes, None)?;
        assert_eq!(unkeyed.transparency, TransparencyClass::Opaque);
        assert_eq!(&unkeyed.rgba[..4], &[0, 0, 255, 255]);
        let image = decode_texture(&bytes, Some(BLUE))?;
        assert_eq!((image.width, image.height), (8, 2));
        assert_eq!(image.transparency, TransparencyClass::PartialCutout);
        assert_eq!(image.rgba, expected, "bpp {bpp}");
        assert!(!image.is_fully_transparent());
    }
    Ok(())
}

// BmpDecoder.AttemptToFindColorTable examines the gap before the pixels
// when biClrUsed is zero. An empty gap or uniform 00/FF means use defaults.
fn implicit_bitmap(bits: u16, palette: &[u8]) -> Vec<u8> {
    let mut data = bitmap(bits);
    let old_offset = 54 + (4 << bits);
    data.splice(54..old_offset, palette.iter().copied());
    let size = data.len() as u32;
    data[2..6].copy_from_slice(&size.to_le_bytes());
    data[10..14].copy_from_slice(&(54 + palette.len() as u32).to_le_bytes());
    data[46..50].fill(0);
    data
}

#[test]
fn implicit_bmp_palettes_follow_openbve_windows_colors_before_keying() -> Test {
    let mono = decode_texture(&implicit_bitmap(1, &[]), None)?;
    assert_eq!(&mono.rgba[4..12], &[0, 0, 0, 255, 255, 255, 255, 255]);

    // Windows16ColorPalette has pure blue at both indices 12 and 14.
    let mut four = implicit_bitmap(4, &[0xff; 64]);
    let top_row = four.len() - 4;
    four[top_row..top_row + 2].copy_from_slice(&[0x9c, 0xe7]);
    let keyed = decode_texture(&four, Some(BLUE))?;
    assert_eq!(
        &keyed.rgba[..16],
        &[
            255, 0, 0, 255, 255, 0, 0, 0, 255, 0, 0, 0, 192, 192, 192, 255
        ]
    );
    assert_eq!(keyed.transparency, TransparencyClass::PartialCutout);

    let mut eight = implicit_bitmap(8, &[0; 1024]);
    let top_row = eight.len() - 8;
    eight[top_row..top_row + 4].copy_from_slice(&[7, 210, 251, 255]);
    let image = decode_texture(&eight, None)?;
    assert_eq!(
        &image.rgba[..16],
        &[
            51, 43, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255
        ]
    );
    Ok(())
}

#[test]
fn short_undeclared_bmp_palette_preserves_authored_colors() -> Test {
    let bytes = implicit_bitmap(8, &[255, 0, 0, 0, 0, 0, 255, 0]);
    assert_eq!(
        decode_texture(&bytes, Some(BLUE))?,
        decode_texture(&bitmap(8), Some(BLUE))?
    );
    Ok(())
}

#[test]
fn every_supported_ace_layout_matches_raw_and_zlib_goldens() -> Test {
    let mut rows = 0;
    for line in golden()?.lines().skip(4) {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [kind, channels, w, h, raw, zlib, rgba] = columns.as_slice() else {
            return Err("bad ACE fixture".into());
        };
        let expected = unhex(rgba)?;
        for bytes in [unhex(raw)?, unhex(zlib)?] {
            let image = decode_texture(&bytes, None)?;
            assert_eq!((image.width, image.height), (w.parse()?, h.parse()?));
            assert_eq!(image.rgba, expected, "{kind}/{channels}");
            let class = match (*kind, *channels) {
                ("16", "4") | ("18", "4") => TransparencyClass::PartialCutout,
                ("17", "5") => TransparencyClass::SmoothAlpha,
                _ => TransparencyClass::Opaque,
            };
            assert_eq!(image.transparency, class);
            // ACE RGB becomes black on key; RGBAlpha uses the preceding texel.
            let key = [expected[0], expected[1], expected[2]];
            let keyed = decode_texture(&bytes, Some(key))?;
            let neutral = if *channels == "3" { 0 } else { 128 };
            assert_eq!(&keyed.rgba[..4], &[neutral, neutral, neutral, 0]);
        }
        rows += 1;
    }
    assert_eq!(rows, 5);
    Ok(())
}

#[test]
fn bad_ace_headers_offsets_and_lengths_are_typed_errors() -> Test {
    for line in golden()?.lines().skip(4) {
        let columns: Vec<_> = line.split_whitespace().collect();
        let raw = unhex(columns[4])?;
        let packed = unhex(columns[5])?;
        for len in 0..raw.len() {
            assert!(
                decode_texture(&raw[..len], None).is_err(),
                "raw prefix {len} was accepted"
            );
        }
        for index in [
            8,
            16,
            24,
            28,
            32,
            36,
            168 + 16 * columns[1].parse::<usize>()?,
        ] {
            let mut invalid = raw.clone();
            invalid[index..index + 4].fill(0xff);
            assert!(
                decode_texture(&invalid, None).is_err(),
                "invalid field at {index}"
            );
        }
        for index in [8, 12, 16, 17] {
            let mut invalid = packed.clone();
            invalid[index..index + 4].fill(0xff);
            assert!(decode_texture(&invalid, None).is_err());
        }
        assert!(decode_texture(&packed[..packed.len() / 2], None).is_err());
    }
    Ok(())
}

fn encoded(image: DynamicImage, format: ImageFormat) -> Result<Vec<u8>, image::ImageError> {
    let mut stream = Cursor::new(Vec::new());
    image.write_to(&mut stream, format)?;
    Ok(stream.into_inner())
}

#[test]
fn loksim_trans_texture_overrides_key_if_and_only_if_sizes_match() -> Test {
    let pixels = RgbaImage::from_raw(3, 1, vec![0, 0, 255, 1, 10, 20, 30, 180, 40, 50, 60, 40])
        .ok_or("pixel count")?;
    let bytes = encoded(pixels.into(), ImageFormat::Png)?;
    let rgb =
        RgbImage::from_raw(3, 1, vec![255, 1, 0, 10, 20, 30, 0, 255, 0]).ok_or("mask size")?;
    let rgba = RgbaImage::from_raw(3, 1, vec![255, 1, 0, 0, 10, 20, 30, 120, 0, 255, 0, 245])
        .ok_or("mask size")?;
    let goldens = golden()?;
    for (row, mask) in [(2, rgb.into()), (3, rgba.into())] {
        let packed = encoded(mask, ImageFormat::Png)?;
        let decoded = decode_texture_with_mask(&bytes, &packed, Some(BLUE))?;
        assert_eq!(
            decoded.rgba,
            unhex(goldens.lines().nth(row).ok_or("missing mask oracle")?)?
        );
        assert_eq!(decoded.transparency, TransparencyClass::SmoothAlpha);
    }
    let fallback = decode_texture_with_mask(&bytes, &bitmap(8), Some(BLUE))?;
    assert_eq!(fallback, decode_texture(&bytes, Some(BLUE))?);
    Ok(())
}

#[test]
fn native_png_rgb_and_gdi_jpeg_choose_different_key_fills() -> Test {
    let rgb = RgbImage::from_pixel(3, 2, image::Rgb(BLUE));
    for (format, fill) in [(ImageFormat::Png, 0), (ImageFormat::Jpeg, 128)] {
        let bytes = encoded(rgb.clone().into(), format)?;
        let original = decode_texture(&bytes, None)?;
        let key = original.rgba[..3].try_into()?;
        let decoded = decode_texture(&bytes, Some(key))?;
        assert_eq!(decoded.rgba, [fill, fill, fill, 0].repeat(6));
    }
    // PngDecoder takes the first (high) byte of a 16-bit RGBA sample.
    let wide =
        image::ImageBuffer::from_pixel(1, 1, image::Rgba([0x00ff_u16, 0x017f, 0xff00, 0x02ff]));
    let data = encoded(DynamicImage::ImageRgba16(wide), ImageFormat::Png)?;
    assert_eq!(decode_texture(&data, None)?.rgba, [0, 1, 255, 2]);
    Ok(())
}

#[test]
fn rgba_key_reclassifies_and_rejects_bad_buffer_lengths() -> Test {
    let mut image = decode_texture(&bitmap(8), None)?;
    assert_eq!(image.apply_color_key(BLUE)?, 6);
    assert_eq!(image.transparency, TransparencyClass::PartialCutout);
    assert_eq!(image.apply_color_key(BLUE)?, 0);
    image.rgba.pop();
    assert!(image.apply_color_key(BLUE).is_err());
    Ok(())
}

#[test]
fn exact_rgb_only_matching_preserves_near_blue_and_original_alpha() -> Test {
    let pixels = vec![0, 0, 254, 255, 0, 0, 255, 178, 1, 0, 255, 1, 0, 1, 255, 255];
    for format in [ImageFormat::Png, ImageFormat::Tiff] {
        let original = RgbaImage::from_raw(2, 2, pixels.clone()).ok_or("bad pixels")?;
        let bytes = encoded(original.into(), format)?;
        let unkeyed = decode_texture(&bytes, None)?;
        assert_eq!(unkeyed.rgba, pixels);
        let image = decode_texture(&bytes, Some(BLUE))?;
        assert_eq!(
            image.rgba,
            [0, 0, 254, 255, 0, 0, 254, 0, 1, 0, 255, 1, 0, 1, 255, 255]
        );
        assert_eq!(image.transparency, TransparencyClass::SmoothAlpha);
        assert!(!image.is_fully_transparent());
    }
    Ok(())
}

#[test]
fn all_transparent_is_distinguishable_from_a_mixed_cutout() -> Test {
    let rgb = RgbImage::from_pixel(4, 1, image::Rgb(BLUE));
    let bytes = encoded(rgb.into(), ImageFormat::Png)?;
    let image = decode_texture(&bytes, Some(BLUE))?;
    assert_eq!(image.transparency, TransparencyClass::PartialCutout);
    assert!(image.is_fully_transparent());
    Ok(())
}

#[test]
fn oversized_gif_and_bitmap_dimensions_are_rejected() {
    let gif = b"GIF89a\xff\xff\xff\xff\x00\x00\x00;";
    assert!(decode_texture(gif, None).is_err());
    let mut oversized = bitmap(1);
    oversized[18..22].copy_from_slice(&i32::MAX.to_le_bytes());
    assert!(decode_texture(&oversized, None).is_err());
}

#[test]
fn gif_retains_palette_rgb_and_composited_frames_with_durations() -> Test {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        for (color, ms) in [([0, 0, 255, 255], 30), ([255, 0, 0, 255], 70)] {
            let pixels = RgbaImage::from_pixel(2, 2, image::Rgba(color));
            encoder.encode_frame(Frame::from_parts(
                pixels,
                0,
                0,
                Delay::from_numer_denom_ms(ms, 1),
            ))?;
        }
    }
    let first = decode_texture(&bytes, Some(BLUE))?;
    let frames = decode_gif_frames(&bytes, Some(BLUE))?.collect::<Result<Vec<_>, _>>()?;
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].image, first);
    assert_eq!(first.rgba, [0, 0, 255, 0].repeat(4));
    assert!(first.is_fully_transparent());
    assert_eq!(frames[1].image.rgba, [255, 0, 0, 255].repeat(4));
    assert_eq!(frames[0].delay, Duration::from_millis(30));
    assert_eq!(frames[1].delay, Duration::from_millis(70));
    Ok(())
}

#[test]
fn jpeg_uses_opaque_alpha_and_preserves_dimensions() -> Test {
    let rgb = RgbImage::from_pixel(12, 9, image::Rgb([20, 80, 150]));
    let bytes = encoded(rgb.into(), ImageFormat::Jpeg)?;
    let image = decode_texture(&bytes, None)?;
    assert_eq!((image.width, image.height), (12, 9));
    assert_eq!(image.transparency, TransparencyClass::Opaque);
    for pixel in image.rgba.as_chunks::<4>().0 {
        assert!(
            pixel[0].abs_diff(20) < 5 && pixel[1].abs_diff(80) < 5 && pixel[2].abs_diff(150) < 5
        );
        assert_eq!(pixel[3], 255);
    }
    Ok(())
}

#[test]
fn filesystem_errors_identify_the_asset() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/texture");
    let missing = path.join("missing texture.png");
    assert!(matches!(load_texture(&missing,None),Err(FormatError::Io{path,..}) if path==missing));
    let broken = path.join("pixels.txt");
    assert!(load_texture(&broken, None).is_err_and(|e| e.to_string().contains("pixels.txt")));
}
