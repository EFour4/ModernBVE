//! Source decoding and diagnostic locations for assets.
//!
//! `reference/OpenBVE-master/source/OpenBveApi/System/TextEncoding.cs` defines
//! codepages, BOM order, the 1 MiB file probe and filename/size exceptions.
//! Studio's `crates/bve-core/src/encoding.rs` and `crates/bve-formats/src/text.rs`
//! supplied UTF-8 validation and chardetng detection. This is a different
//! statistical detector from Ude. Explicit overrides bypass all guessing.
//! Ill-formed bytes are reported at the original location, never replaced.

use crate::FormatError;
use encoding_rs::{
    BIG5, DecoderResult, EUC_KR, Encoding, GB18030, GBK, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE,
    WINDOWS_1252,
};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    ShiftJis,
    Big5,
    Gb18030,
    EucKr,
    Windows1252,
}

impl TextEncoding {
    pub fn codec(self) -> &'static Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
            Self::Big5 => BIG5,
            Self::ShiftJis => SHIFT_JIS,
            Self::EucKr => EUC_KR,
            Self::Gb18030 => GB18030,
            Self::Windows1252 => WINDOWS_1252,
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "65001" | "utf8" | "utf-8" => Some(Self::Utf8),
            "1200" | "utf-16le" | "utf16le" => Some(Self::Utf16Le),
            "1201" | "utf-16be" | "utf16be" => Some(Self::Utf16Be),
            "932" | "cp932" | "sjis" | "shift_jis" | "shift-jis" => Some(Self::ShiftJis),
            "950" | "cp950" | "big5" | "big5-hkscs" => Some(Self::Big5),
            "54936" | "gb18030" | "gbk" | "936" => Some(Self::Gb18030),
            "949" | "cp949" | "euc-kr" => Some(Self::EucKr),
            "1252" | "cp1252" | "windows-1252" => Some(Self::Windows1252),
            _ => None,
        }
    }
}

/// Original byte offset (zero-based) and one-based line and scalar column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLocation {
    pub byte: usize,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug)]
pub struct DecodedText {
    pub text: String,
    pub encoding: TextEncoding,
    pub bom_len: usize,
    line_starts: Vec<usize>,
    // Preserve legacy bytes for non-injective mappings such as Big5-HKSCS.
    legacy: Vec<u8>,
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut bytes = text.bytes().enumerate().peekable();
    while let Some((i, b)) = bytes.next() {
        if b == b'\n' || (b == b'\r' && !matches!(bytes.peek(), Some((_, b'\n')))) {
            starts.push(i + 1);
        }
    }
    starts
}

fn coordinates(text: &str, starts: &[usize], index: usize) -> Option<(usize, usize)> {
    let line = starts.partition_point(|s| *s <= index);
    let start = *starts.get(line.checked_sub(1)?)?;
    Some((line, 1 + text.get(start..index)?.chars().count()))
}

impl DecodedText {
    /// Map a decoded UTF-8 boundary back to the source. Interior bytes of a
    /// Unicode scalar are invalid. Both scalars of a Big5 pair share an offset.
    pub fn location(&self, index: usize) -> Option<SourceLocation> {
        let (line, column) = coordinates(&self.text, &self.line_starts, index)?;
        let byte = match self.encoding {
            TextEncoding::Utf8 => index,
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
                self.text.get(..index)?.encode_utf16().count() * 2
            }
            TextEncoding::Windows1252 => self.text.get(..index)?.chars().count(),
            _ => self.legacy_offset(index)?,
        };
        Some(SourceLocation {
            byte: self.bom_len + byte,
            line,
            column,
        })
    }

    fn legacy_offset(&self, index: usize) -> Option<usize> {
        let mut decoder = self.encoding.codec().new_decoder_without_bom_handling();
        let mut decoded = 0;
        let mut start = 0;
        let mut out = [0u8; 16];
        for (i, b) in self.legacy.iter().enumerate() {
            if decoded == index {
                return Some(start);
            }
            let (status, _, n) = decoder.decode_to_utf8_without_replacement(
                std::slice::from_ref(b),
                &mut out,
                false,
            );
            if status != DecoderResult::InputEmpty {
                return None;
            }
            decoded += n;
            if decoded > index {
                return Some(start);
            }
            if n != 0 {
                start = i + 1;
            }
        }
        (decoded == index).then_some(start)
    }
}

fn bom(bytes: &[u8]) -> Option<(TextEncoding, usize)> {
    match bytes {
        [0xef, 0xbb, 0xbf, ..] => Some((TextEncoding::Utf8, 3)),
        [0xfe, 0xff, ..] => Some((TextEncoding::Utf16Be, 2)),
        [0xff, 0xfe, ..] => Some((TextEncoding::Utf16Le, 2)),
        _ => None,
    }
}

fn guess(bytes: &[u8], path: &Path) -> TextEncoding {
    let sample = &bytes[..bytes.len().min(1_048_576)];
    let complete = bytes.len() == sample.len();
    match std::str::from_utf8(sample) {
        Ok(_) => return TextEncoding::Utf8,
        Err(err) if !complete && err.error_len().is_none() => return TextEncoding::Utf8,
        _ => {}
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(sample, complete);
    let (detected, certain) = detector.guess_assess(None, false);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Legacy exceptions are conditional on both the detector output and size.
    match (detected.name(), name.as_str(), bytes.len()) {
        ("Big5", "stoklosy.b3d", 18256)
        | ("windows-1255", "xdbetulasmall.csv", 406)
        | ("GBK" | "gb18030", "people6.b3d", 377) => return TextEncoding::Windows1252,
        ("windows-1251", "585tc1.csv", 37302) | ("x-mac-cyrillic", "exit01.csv", 752) => {
            return TextEncoding::ShiftJis;
        }
        ("windows-1252", _, 62861 | 2101 | 2107 | 5330 | 506) | ("IBM866", _, 348) => {
            return TextEncoding::Big5;
        }
        (_, "road2.x", 4954) if !certain => return TextEncoding::ShiftJis,
        _ => {}
    }
    if detected == SHIFT_JIS {
        return TextEncoding::ShiftJis;
    }
    if detected == BIG5 {
        return TextEncoding::Big5;
    }
    if detected == GBK || detected == GB18030 {
        return TextEncoding::Gb18030;
    }
    if detected == EUC_KR {
        return TextEncoding::EucKr;
    }
    if detected == WINDOWS_1252 && certain {
        return TextEncoding::Windows1252;
    }
    // For short Japanese/Chinese names the statistical winner can be an
    // unrelated codec. Keep the donor's strict validation and kana evidence.
    let sjis = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(sample);
    let big5 = BIG5.decode_without_bom_handling_and_without_replacement(sample);
    if sjis.is_some_and(|s| s.chars().any(|c| matches!(c, 'ぁ'..='ヿ'))) {
        TextEncoding::ShiftJis
    } else if big5.is_some() && sample.iter().filter(|b| !b.is_ascii()).count() >= 4 {
        TextEncoding::Big5
    } else {
        TextEncoding::Windows1252
    }
}

/// Decode a file without altering whitespace, CR, LF or CRLF delimiters.
pub fn read_text(path: &Path, explicit: Option<TextEncoding>) -> Result<DecodedText, FormatError> {
    let bytes = fs::read(path).map_err(|source| FormatError::io(path, source))?;
    decode_text(&bytes, path, explicit)
}

/// Decode a complete byte buffer. Explicit encoding takes precedence over the
/// BOM. A matching BOM is metadata and is omitted from the decoded string.
pub fn decode_text(
    bytes: &[u8],
    path: &Path,
    explicit: Option<TextEncoding>,
) -> Result<DecodedText, FormatError> {
    let marker = bom(bytes);
    let encoding = explicit
        .or(marker.map(|v| v.0))
        .unwrap_or_else(|| guess(bytes, path));
    let bom_len = marker.filter(|v| v.0 == encoding).map_or(0, |v| v.1);
    let body = &bytes[bom_len..];
    let mut decoder = encoding.codec().new_decoder_without_bom_handling();
    let size = decoder
        .max_utf8_buffer_length_without_replacement(body.len())
        .ok_or_else(|| FormatError::Invalid("text size overflow".into()))?;
    let mut text = String::new();
    text.try_reserve(size)
        .map_err(|e| FormatError::Invalid(e.to_string()))?;
    let (status, read) = decoder.decode_to_string_without_replacement(body, &mut text, true);
    let starts = line_starts(&text);
    match status {
        DecoderResult::InputEmpty => {}
        DecoderResult::Malformed(length, after) => {
            let (line, column) = coordinates(&text, &starts, text.len())
                .ok_or_else(|| FormatError::Invalid("bad text boundary".into()))?;
            return Err(FormatError::Encoding {
                path: path.to_owned(),
                line,
                column,
                offset: bom_len + read.saturating_sub(usize::from(length) + usize::from(after)),
                encoding: encoding.codec().name(),
            });
        }
        DecoderResult::OutputFull => {
            return Err(FormatError::Invalid("text exceeded decoder bound".into()));
        }
    }
    let legacy = match encoding {
        TextEncoding::ShiftJis
        | TextEncoding::Big5
        | TextEncoding::Gb18030
        | TextEncoding::EucKr => body.to_vec(),
        _ => Vec::new(),
    };
    Ok(DecodedText {
        text,
        encoding,
        bom_len,
        line_starts: starts,
        legacy,
    })
}
