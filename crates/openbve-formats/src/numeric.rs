//! Finite decimal fields shared by CSV, B3D and animated assets.
//! `reference/OpenBVE-master/source/OpenBveApi/Math/Math.cs`
//! defines NumberFormats.TryParseDoubleVb6 and TrimInside.

// NumberFormats.TryParseDoubleVb6 removes whitespace and accepts the
// longest numeric prefix. Avoid scanning arbitrary trailing comments.
pub(crate) fn number(s: &str) -> Option<f64> {
    if let Ok(v) = s.parse::<f64>() {
        return v.is_finite().then_some(v);
    }
    let mut v = s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    if let Some(c @ ('—' | '–' | '�')) = v.chars().next() {
        v.replace_range(..c.len_utf8(), "-");
    }
    // Scan once rather than retrying every shorter prefix of a long field.
    fn unsigned(s: &str) -> &str {
        s.strip_prefix(['+', '-']).unwrap_or(s)
    }
    fn digits(s: &str) -> &str {
        s.trim_start_matches(|c: char| c.is_ascii_digit())
    }
    let mut tail = digits(unsigned(&v));
    if let Some(fraction) = tail.strip_prefix('.') {
        tail = digits(fraction);
    }
    if let Some(exponent) = tail.strip_prefix(['e', 'E']) {
        let exponent = unsigned(exponent);
        let rest = digits(exponent);
        if rest.len() < exponent.len() {
            tail = rest;
        }
    }
    v[..v.len() - tail.len()]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}
