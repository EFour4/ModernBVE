//! Explicit steam equipment metadata, not a consist or traction importer.
//! Plugins/Train.MsTs/Train/VehicleParser.cs:440–516,666–705,1476–1489.
//! Search the first top-level Engine block, never Wagon, comments or couplers.
use crate::FormatError;
use std::{fs::File, io::Read, path::Path};
const MAX_SIZE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SteamEquipment {
    pub automatic: bool,
}
fn invalid(s: &str) -> FormatError {
    FormatError::Invalid(format!("MSTS steam engine: {s}"))
}

impl SteamEquipment {
    pub fn read(path: &Path) -> Result<Self, FormatError> {
        let file = File::open(path).map_err(|e| FormatError::io(path, e))?;
        let mut data = Vec::new();
        file.take(MAX_SIZE + 1)
            .read_to_end(&mut data)
            .map_err(|e| FormatError::io(path, e))?;
        Self::from_bytes(&data)
    }
    fn from_bytes(data: &[u8]) -> Result<Self, FormatError> {
        if data.len() as u64 > MAX_SIZE {
            return Err(invalid("file exceeds 16 MiB"));
        }
        let wide = data.starts_with(&[255, 254]);
        let base = data.strip_prefix(&[255, 254]).unwrap_or(data);
        let (magic, body) = base
            .split_at_checked(if wide { 32 } else { 16 })
            .ok_or_else(|| invalid("missing header"))?;
        let encoding = if wide {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::WINDOWS_1252
        };
        let magic = encoding.decode_without_bom_handling(magic).0;
        let mut expanded = Vec::new();
        let stream = if magic.starts_with("SIMISA@F") {
            flate2::read::ZlibDecoder::new(body)
                .take(MAX_SIZE + 1)
                .read_to_end(&mut expanded)
                .map_err(|_| invalid("invalid zlib data"))?;
            if expanded.len() as u64 > MAX_SIZE {
                return Err(invalid("inflated file exceeds 16 MiB"));
            }
            expanded.as_slice()
        } else if magic.starts_with("SIMISA@@") {
            body
        } else {
            return Err(invalid("invalid SIMISA header"));
        };
        let (raw, _, bad) = encoding.decode(stream);
        if bad || raw.as_bytes().get(7) != Some(&b't') {
            return Err(FormatError::Unsupported(
                "Expected a textual SIMISA .eng engine".into(),
            ));
        }
        let body = raw
            .get(16..)
            .ok_or_else(|| invalid("truncated text subheader"))?;
        Self::parse(body)
    }
    fn parse(body: &str) -> Result<Self, FormatError> {
        let mut depth = 0_usize;
        let mut wagon = false;
        let mut saw_engine = false;
        let mut active = false;
        let mut steam = false;
        let mut automatic = false;
        let mut pending = "";
        let mut field = "";
        let mut rest = body.trim_start();
        while !rest.is_empty() {
            match rest.as_bytes()[0] {
                b'(' => {
                    if depth == 0 {
                        wagon |= pending.eq_ignore_ascii_case("Wagon");
                        active = !saw_engine && pending.eq_ignore_ascii_case("Engine");
                        saw_engine |= active;
                    }
                    if depth == 1 && active {
                        field = pending;
                    }
                    depth += 1;
                    pending = "";
                    rest = &rest[1..];
                }
                b')' => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| invalid("unexpected closing parenthesis"))?;
                    field = "";
                    pending = "";
                    rest = &rest[1..];
                }
                _ => {
                    let quoted = rest.starts_with('"');
                    let word = if quoted {
                        let end = rest[1..]
                            .match_indices('"')
                            .find(|(i, _)| rest.as_bytes()[*i] != b'\\')
                            .map(|(i, _)| i + 1)
                            .ok_or_else(|| invalid("unterminated string"))?;
                        let token = &rest[1..end];
                        rest = &rest[end + 1..];
                        token
                    } else {
                        let end = rest
                            .find(|c: char| c == '(' || c == ')' || c.is_whitespace())
                            .unwrap_or(rest.len());
                        let token = &rest[..end];
                        rest = &rest[end..];
                        token
                    };
                    if active && depth == 2 {
                        if field.eq_ignore_ascii_case("Type") {
                            steam = word.eq_ignore_ascii_case("Steam");
                        }
                        if field.eq_ignore_ascii_case("SteamCylinderCocksOperation") {
                            automatic |= word.eq_ignore_ascii_case("Automatic");
                        }
                        field = "";
                    }
                    pending = if quoted { "" } else { word };
                }
            }
            rest = rest.trim_start();
        }
        if depth != 0 || !wagon || !saw_engine {
            return Err(invalid("expected balanced Wagon and Engine blocks"));
        }
        if !steam {
            return Err(invalid("Engine Type must be Steam"));
        }
        Ok(Self { automatic })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEADER: &str = "SIMISA@@@@@@@@@@JINX0D0t______\r\n";
    #[test]
    fn scoped_metadata_handles_plain_and_utf16_engine_blocks() -> Result<(), FormatError> {
        let text = format!(
            "{HEADER}Engine ( \"Unit 1\" Type ( Steam ) Coupling ( Type ( Chain ) ) SteamCylinderCocksOperation( Automatic ) ) Wagon ( Unit Type ( Engine ) )"
        );
        let wide: Vec<_> = std::iter::once(0xfeff)
            .chain(text.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(SteamEquipment::from_bytes(&wide)?.automatic);
        assert!(SteamEquipment::from_bytes(text.as_bytes())?.automatic);
        assert!(!SteamEquipment::parse("Wagon ( loco ) Engine ( loco Type(Steam) )")?.automatic);
        Ok(())
    }
    #[test]
    fn rejects_nonsteam_and_ignores_spoofed_tokens() {
        for input in [
            "Wagon(x Type(Steam)) Engine(x Type(Electric))",
            "Engine(x Type(Steam))",
            "Wagon(x) Engine(x Type(Diesel) Comment( Type(Steam) ) )",
            "Wagon(x) Engine(x Type(Diesel) Name(\"Type ( Steam )\"))",
            "Wagon(x) Engine(x Type(Diesel)) Engine(y Type(Steam))",
            "Wagon(x) Engine(x Type(Steam)",
        ] {
            assert!(SteamEquipment::parse(input).is_err(), "{input}");
        }
        assert!(
            SteamEquipment::from_bytes(
                b"SIMISA@@@@@@@@@@JINX0D0b________Wagon(x) Engine(x Type(Steam))"
            )
            .is_err()
        );
    }
}
