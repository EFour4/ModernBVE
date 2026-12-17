//! The fixture generator compiles CombineFile and CombineDirectory from
//! reference/OpenBVE-master/source/OpenBveApi/System/Path.cs and writes the
//! object files with .NET codepages 932 and 950. The expected names are literal.
//! BOM/codepage cases follow OpenBveApi/System/TextEncoding.cs.

#![forbid(unsafe_code)]

use openbve_formats::{
    FormatError,
    encoding::{TextEncoding, decode_text, read_text},
    vfs::{AssetVfs, combine_directory, combine_directory_with_query, combine_file},
};
use std::{
    error::Error,
    path::{Path, PathBuf},
};
type Test = Result<(), Box<dyn Error>>;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/text")
}

#[test]
fn legacy_objects_resolve_across_mixed_case_directories() -> Test {
    let root = fixture();
    let vfs = AssetVfs::new(&root)?;
    for (name, encoding) in [
        ("Object/駅/日本.csv", TextEncoding::ShiftJis),
        ("Train/車庫/車站.csv", TextEncoding::Big5),
    ] {
        let file = root.join(name);
        let decoded = read_text(&file, None)?;
        assert_eq!(decoded.encoding, encoding);
        let raw = decoded.text.split_once(',').ok_or("missing texture")?.1;
        let resolved = vfs.file(file.parent().ok_or("no directory")?, raw)?;
        assert!(resolved.0.ends_with("Train/車庫/藍色.BMP"));
        assert_eq!(std::fs::metadata(resolved)?.len(), 58);
        let offset = decoded.text.find("藍色").ok_or("incorrect decoding")?;
        let loc = decoded.location(offset).ok_or("missing location")?;
        assert_eq!(loc.line, 2);
        assert_eq!(
            loc.column,
            decoded
                .text
                .lines()
                .nth(1)
                .ok_or("line missing")?
                .split("藍色")
                .next()
                .ok_or("name missing")?
                .chars()
                .count()
                + 1
        );
        let expected = encoding.codec().encode(&decoded.text[..offset]).0.len();
        assert_eq!(loc.byte, expected);
    }
    Ok(())
}

#[test]
fn reference_fallback_and_period_runs() -> Test {
    let base = fixture().join("Object/駅");
    assert!(
        combine_file(&base, r"missing ?? ...\Train\車庫/藍色.BMP")?
            .0
            .is_file()
    );
    assert!(combine_file(&base, "日本.csv ?? missing")?.0.is_file());
    assert!(
        combine_directory(&base, r"..\../tRaIn")?
            .0
            .ends_with("Train")
    );
    assert!(combine_directory(&base, ". ?? absent")?.0.ends_with("駅"));
    assert!(
        combine_directory_with_query(&base, ".../Train?x=1")?
            .0
            .ends_with("Train?x=1")
    );
    assert!(
        combine_file(&base, "missing.csv")?
            .0
            .ends_with("missing.csv")
    );
    for bad in [
        "",
        ".",
        "..",
        "a/...",
        "C:/outside",
        "a?x",
        "a|b",
        "bad\0file",
    ] {
        assert!(combine_file(&base, bad).is_err(), "{bad}");
    }
    let vfs = AssetVfs::new(&fixture())?;
    assert!(vfs.file(&base, "..\\..\\..\\outside.csv").is_err());
    assert!(vfs.directory(&base, "....").is_err());
    Ok(())
}

#[test]
fn ordinal_matching_does_not_fold_dotless_i_into_ascii() -> Test {
    // Path.cs uses StringComparison.OrdinalIgnoreCase. Full uppercase mapping
    // would incorrectly match Traın to Train and select the first alternative.
    let path = combine_directory(&fixture(), "Traın ?? Object")?;
    assert!(path.0.ends_with("Object"));
    Ok(())
}

#[test]
fn bom_preserves_newlines_surrogates_and_original_offsets() -> Test {
    for (enc, bom) in [
        (TextEncoding::Utf8, &[239, 187, 191][..]),
        (TextEncoding::Utf16Le, &[255, 254]),
        (TextEncoding::Utf16Be, &[254, 255]),
    ] {
        let input = "車🚆\r\n東\r駅\n終";
        let mut bytes = bom.to_vec();
        if enc == TextEncoding::Utf8 {
            bytes.extend(input.as_bytes());
        } else {
            for ch in input.encode_utf16() {
                bytes.extend(if enc == TextEncoding::Utf16Le {
                    ch.to_le_bytes()
                } else {
                    ch.to_be_bytes()
                });
            }
        }
        let d = decode_text(&bytes, Path::new("a"), None)?;
        assert_eq!(d.encoding, enc);
        assert_eq!(d.text, input);
        for (needle, line, column) in [
            ("車", 1, 1),
            ("🚆", 1, 2),
            ("東", 2, 1),
            ("駅", 3, 1),
            ("終", 4, 1),
        ] {
            let off = input.find(needle).ok_or("missing character")?;
            let loc = d.location(off).ok_or("bad location")?;
            assert_eq!((loc.line, loc.column), (line, column));
            let expected = if enc == TextEncoding::Utf8 {
                off
            } else {
                input[..off].encode_utf16().count() * 2
            };
            assert_eq!(loc.byte, bom.len() + expected);
        }
        assert_eq!(
            d.location(input.len()).ok_or("missing EOF")?.byte,
            bytes.len()
        );
        assert!(d.location(1).is_none());
    }
    Ok(())
}

#[test]
fn explicit_legacy_codecs_and_multibyte_locations() -> Test {
    for (enc, text) in [
        (TextEncoding::Gb18030, "铁路🚆"),
        (TextEncoding::EucKr, "철도"),
        (TextEncoding::Windows1252, "café €"),
        (TextEncoding::ShiftJis, "電車"),
        (TextEncoding::Big5, "臺灣"),
    ] {
        let (encoded, _, errors) = enc.codec().encode(text);
        assert!(!errors);
        let d = decode_text(&encoded, Path::new("file"), Some(enc))?;
        assert_eq!(d.text, text);
        assert_eq!(
            d.location(text.len()).ok_or("missing EOF")?.byte,
            encoded.len()
        );
    }
    // One Big5 sequence maps to a pair of scalars (U+00CA and U+0304).
    let d = decode_text(
        &[0x88, 0x62, b'X'],
        Path::new("file"),
        Some(TextEncoding::Big5),
    )?;
    assert_eq!(d.text, "Ê\u{304}X");
    assert_eq!(d.location(2).ok_or("second scalar")?.byte, 0);
    assert_eq!(d.location(4).ok_or("following scalar")?.byte, 2);
    Ok(())
}

#[test]
fn malformed_data_reports_first_source_byte_without_replacement() {
    for (enc, bytes, index) in [
        (
            TextEncoding::Utf8,
            &[239, 187, 191, 65, 13, 10, 66, 0xff][..],
            7,
        ),
        (TextEncoding::ShiftJis, &[65, 13, 10, 66, 0x82], 4),
        (
            TextEncoding::Utf16Le,
            &[255, 254, 65, 0, 13, 0, 10, 0, 66, 0, 0],
            10,
        ),
    ] {
        let err = decode_text(bytes, Path::new("bad.csv"), Some(enc));
        assert!(
            matches!(err,Err(FormatError::Encoding{offset,line:2,column:2,..}) if offset==index),
            "{err:?}"
        );
    }
}
