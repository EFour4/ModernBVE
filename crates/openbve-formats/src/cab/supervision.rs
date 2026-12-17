//! Train.OpenBve/Sound/SoundCfg.Xml.cs:426-446,626-637.
use super::*;
use glam::DVec3;

#[derive(Clone, Debug)]
pub struct SupervisionSound {
    pub name: String,
    pub position: DVec3,
    pub has_position: bool,
    pub radius: f64,
}
/// Driver supervision Alert, Alarm, Reset in that order.
pub fn read_supervision_sounds(
    files: &AssetVfs,
) -> Result<[Option<SupervisionSound>; 3], FormatError> {
    read_sounds(
        files,
        "DriverSupervisionDevice",
        ["Alert", "Alarm", "Reset"],
    )
}

/// SoundCfg.Xml.cs:406-424, external release and in-cab feedback.
pub fn read_coupler_sounds(files: &AssetVfs) -> Result<[Option<SupervisionSound>; 2], FormatError> {
    read_sounds(files, "Coupler", ["Uncouple", "UncoupleCab"])
}

fn read_sounds<const N: usize>(
    files: &AssetVfs,
    section: &str,
    cues: [&str; N],
) -> Result<[Option<SupervisionSound>; N], FormatError> {
    let path = files.file(Path::new("."), "sound.xml")?.0;
    if !path.is_file() {
        return Ok(std::array::from_fn(|_| None));
    }
    let source = read_text(&path, None)?.text;
    let doc = roxmltree::Document::parse(&source).map_err(|e| {
        FormatError::parse(
            &path,
            e.pos().row as usize,
            e.pos().col as usize,
            e.to_string(),
        )
    })?;
    let Some(group) = doc.descendants().find(|node| {
        node.tag_name().name().eq_ignore_ascii_case(section)
            && node
                .parent_element()
                .is_some_and(|parent| parent.tag_name().name().eq_ignore_ascii_case("CarSounds"))
    }) else {
        return Ok(std::array::from_fn(|_| None));
    };
    Ok(cues.map(|cue| {
        let block = group
            .children()
            .find(|n| n.tag_name().name().eq_ignore_ascii_case(cue))?;
        let text = |field: &str| {
            block
                .children()
                .find(|n| n.tag_name().name().eq_ignore_ascii_case(field))
                .and_then(|n| n.text())
                .map(str::trim)
        };
        let name = text("FileName").filter(|s| !s.is_empty())?.to_owned();
        let number = |s: &str| s.trim().parse::<f64>().ok().filter(|x| x.is_finite());
        let radius = text("Radius")
            .and_then(number)
            .filter(|v| *v > 0.)
            .unwrap_or(5.);
        let mut coords = text("Position")
            .unwrap_or_default()
            .split(',')
            .map(|s| number(s).unwrap_or_default());
        let position =
            DVec3::from_array(std::array::from_fn(|_| coords.next().unwrap_or_default()));
        Some(SupervisionSound {
            name,
            position,
            has_position: text("Position").is_some(),
            radius,
        })
    }))
}
