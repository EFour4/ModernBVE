//! XOF token normalization for text, little-endian binary and MSZIP chunks.
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/TokenID.cs`,
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/Block.cs` and
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/MsZip.cs`.
//! Compressed sizes include CK,
//! and each block after the first uses the previous output as a dictionary.

use super::{FormatError, Path, Result, TextEncoding, decode_text, invalid};
use flate2::{Decompress, FlushDecompress, Status};

#[derive(Debug)]
pub(super) enum Token {
    Name(String),
    Number(f64),
    Open,
    Close,
}

fn take<'a>(input: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
    let (bytes, next) = input
        .split_at_checked(count)
        .ok_or_else(|| invalid("truncated byte stream"))?;
    *input = next;
    Ok(bytes)
}

fn array<const N: usize>(input: &mut &[u8]) -> Result<[u8; N]> {
    take(input, N)?
        .try_into()
        .map_err(|_| invalid("invalid token length"))
}

fn word(input: &mut &[u8]) -> Result<u16> {
    Ok(u16::from_le_bytes(array(input)?))
}
fn dword(input: &mut &[u8]) -> Result<u32> {
    Ok(u32::from_le_bytes(array(input)?))
}

pub(super) fn inflate(mut data: &[u8]) -> Result<Vec<u8>> {
    // Several writers store imprecise total lengths, so never allocate from
    // that field. Validate each block independently.
    let _total = dword(&mut data)?;
    let mut out = Vec::new();
    let mut previous = 0;
    while !data.is_empty() {
        let uncompressed = usize::from(word(&mut data)?);
        let compressed = usize::from(word(&mut data)?);
        if !(2..=32786).contains(&compressed)
            || uncompressed > 32768
            || take(&mut data, 2)? != b"CK"
        {
            return Err(invalid("invalid MSZIP block"));
        }
        let size = compressed - 2;
        let available = size.min(data.len());
        let mut block = take(&mut data, available)?.to_vec();
        // Some final blocks omit trailing zeroes (OpenBVE issue 1150).
        block.resize(size, 0);
        let mut decoder = Decompress::new(false);
        if !out.is_empty() {
            decoder
                .set_dictionary(&out[previous..])
                .map_err(|e| invalid(e.to_string()))?;
        }
        previous = out.len();
        let mut chunk = vec![0; uncompressed + 1];
        let status = decoder
            .decompress(&block, &mut chunk, FlushDecompress::Finish)
            .map_err(|e| invalid(e.to_string()))?;
        if status != Status::StreamEnd || decoder.total_out() != uncompressed as u64 {
            return Err(invalid("incorrect MSZIP expanded length"));
        }
        out.extend_from_slice(&chunk[..uncompressed]);
    }
    Ok(out)
}

pub(super) fn binary(
    mut input: &[u8],
    wide: bool,
    path: &Path,
    encoding: Option<TextEncoding>,
) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    while !input.is_empty() {
        let tag = word(&mut input)?;
        match tag {
            1 | 2 => {
                let count = dword(&mut input)? as usize;
                let bytes = take(&mut input, count)?;
                let name = decode_text(bytes, path, encoding)?.text;
                tokens.push(Token::Name(name.trim_end_matches('\0').to_owned()));
            }
            3 => tokens.push(Token::Number(f64::from(dword(&mut input)?))),
            5 => {
                take(&mut input, 16)?;
            }
            6 | 7 => {
                let count = dword(&mut input)? as usize;
                let stride = if tag == 7 && wide { 8 } else { 4 };
                if count > input.len() / stride {
                    return Err(invalid("truncated numeric list"));
                }
                for _ in 0..count {
                    let value = if tag == 6 {
                        f64::from(dword(&mut input)?)
                    } else if wide {
                        f64::from_le_bytes(array(&mut input)?)
                    } else {
                        f64::from(f32::from_le_bytes(array(&mut input)?))
                    };
                    tokens.push(Token::Number(value));
                }
            }
            10 => tokens.push(Token::Open),
            11 => tokens.push(Token::Close),
            31 => tokens.push(Token::Name("template".into())),
            12..=20 | 40..=52 => {} // separators and primitive types in template definitions
            _ => {
                return Err(FormatError::Unsupported(format!(
                    "XOF binary token {tag:#x}"
                )));
            }
        }
    }
    Ok(tokens)
}

pub(super) fn textual(mut input: &str) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    while !input.is_empty() {
        input = input.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';'));
        if input.is_empty() {
            break;
        }
        if input.starts_with('#') || input.starts_with("//") {
            input = &input[input.find(['\r', '\n']).unwrap_or(input.len())..];
        } else if let Some(rest) = input.strip_prefix('"') {
            let (s, tail) = rest
                .split_once('"')
                .ok_or_else(|| invalid("unterminated quoted filename"))?;
            tokens.push(Token::Name(s.to_owned()));
            input = tail;
        } else if let Some(rest) = input.strip_prefix('{') {
            tokens.push(Token::Open);
            input = rest;
        } else if let Some(rest) = input.strip_prefix('}') {
            tokens.push(Token::Close);
            input = rest;
        } else {
            let end = input
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | ';' | '{' | '}' | '#' | '"' | '/')
                })
                .unwrap_or(input.len());
            if end == 0 {
                return Err(invalid("unexpected token in text"));
            }
            let value = &input[..end];
            input = &input[end..];
            tokens.push(if let Ok(n) = value.parse::<f64>() {
                Token::Number(n)
            } else {
                Token::Name(value.to_owned())
            });
        }
    }
    Ok(tokens)
}
