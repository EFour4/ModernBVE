//! Route.TfoXML. See OpenBVE/Parsers/Script/TrackFollowingObjectParser.cs
//! and the waypoint model in Studio bve-core (LICENSE-Studio-MIT).
use super::{Fields, read};
use crate::{
    FormatError,
    route::{Command, RailId, Side, time},
    vfs::combine_directory,
};
use openbve_math::TrackDistance;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_approach_and_station_dwell() -> Result<(), FormatError> {
        let xml = r#"<openBVE><TrackFollowingObject><Definition><AppearanceTime>07.3944</AppearanceTime><LeaveTime>00.0700</LeaveTime></Definition><Train><Directory>.</Directory></Train><Stops>
        <Stop><StopPosition>2924.5</StopPosition><StopTime>00.0017</StopTime><Direction>-1</Direction><Rail>1</Rail><Accelerate>3.6</Accelerate><TargetSpeed>70</TargetSpeed></Stop>
        <Stop><StopPosition>999.5</StopPosition><Decelerate>3.6</Decelerate><Doors>-1</Doors><StopTime>00.0300</StopTime><Rail>1</Rail></Stop>
        </Stops></TrackFollowingObject></openBVE>"#;
        let doc = roxmltree::Document::parse(xml)
            .map_err(|e| FormatError::parse(Path::new("fixture"), 1, 1, e.to_string()))?;
        let t = parse(
            doc.root_element(),
            Path::new(env!("CARGO_MANIFEST_DIR")),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        )?;
        assert_eq!((t.start, t.lifetime), (27584., 420.));
        assert_eq!(t.stops[0].direction, Some(-1));
        assert_eq!(t.stops[0].accelerate, 1.);
        assert_eq!(t.stops[1].doors, Side::Left);
        assert_eq!(t.stops[1].dwell, 180.);
        assert_eq!(t.stops[1].rail, RailId(1));
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ScriptedService {
    pub directory: PathBuf,
    pub reversed: bool,
    pub start: f64,
    pub lifetime: f64,
    pub appearance: [TrackDistance; 2],
    pub stops: Vec<TravelPoint>,
}

#[derive(Debug, Clone, Copy)]
pub struct TravelPoint {
    pub position: TrackDistance,
    pub rail: RailId,
    /// Stops set the outgoing direction. Passing points inherit it.
    pub direction: Option<i8>,
    pub doors: Side,
    pub dwell: f64,
    pub accelerate: f64,
    pub decelerate: f64,
    pub target: f64,
    pub passing: f64,
}

pub(crate) fn service(
    root: &Path,
    objects: &Path,
    c: &Command,
) -> Result<ScriptedService, FormatError> {
    read(root, c, |n, base| parse(n, base, objects))
}
fn parse(
    node: roxmltree::Node<'_, '_>,
    base: &Path,
    objects: &Path,
) -> Result<ScriptedService, FormatError> {
    let invalid = |msg: &str| FormatError::parse(base, 1, 1, msg);
    let t = node
        .child("TrackFollowingObject")
        .ok_or_else(|| invalid("missing TrackFollowingObject"))?;
    let d = t
        .child("Definition")
        .ok_or_else(|| invalid("expected scripted train Definition"))?;
    let train = t.child("Train").ok_or_else(|| invalid("missing Train"))?;
    let name = train.value("Directory");
    if name.is_empty() {
        return Err(invalid("missing scripted train directory"));
    }
    let directory = [base, objects]
        .iter()
        .find_map(|root| combine_directory(root, name).ok().filter(|p| p.0.is_dir()))
        .ok_or_else(|| invalid(&format!("missing train directory {name}")))?
        .0;
    let mut stops = Vec::new();
    for group in t.children().filter(|n| {
        matches!(
            n.tag_name().name().to_ascii_lowercase().as_str(),
            "points" | "stops"
        )
    }) {
        for p in group.children().filter(|n| n.is_element()) {
            let stop = p.tag_name().name().eq_ignore_ascii_case("Stop");
            if !stop && !p.tag_name().name().eq_ignore_ascii_case("Point") {
                return Err(invalid("expected Stop or Point"));
            }
            let rate = |key| p.num(key).unwrap_or_default().max(0.) / 3.6;
            let doors = match p.value("Doors").to_ascii_lowercase().as_str() {
                "l" | "left" => Side::Left,
                "r" | "right" => Side::Right,
                "b" | "both" => Side::Both,
                _ => match p.int("Doors").unwrap_or_default().signum() {
                    -1 => Side::Left,
                    1 => Side::Right,
                    _ => Side::None,
                },
            };
            stops.push(TravelPoint {
                position: TrackDistance(
                    p.num("StopPosition")
                        .or_else(|| p.num("Position"))
                        .ok_or_else(|| invalid("missing travel position"))?,
                ),
                rail: RailId(p.int("Rail").unwrap_or_default().max(0)),
                direction: stop.then(|| {
                    if p.value("Direction").eq_ignore_ascii_case("r")
                        || p.int("Direction") == Some(-1)
                    {
                        -1
                    } else {
                        1
                    }
                }),
                doors: if stop { doors } else { Side::None },
                dwell: if stop {
                    time(p.value("StopTime")).unwrap_or_default()
                } else {
                    0.
                },
                accelerate: rate("Accelerate"),
                decelerate: rate("Decelerate"),
                target: rate("TargetSpeed"),
                passing: if stop { 0. } else { rate("PassingSpeed") },
            });
        }
    }
    if stops.len() < 2
        || stops.first().and_then(|p| p.direction).is_none()
        || stops.last().and_then(|p| p.direction).is_none()
    {
        return Err(invalid("first and last travel points must be stops"));
    }
    Ok(ScriptedService {
        directory,
        reversed: train.flag("Reversed"),
        start: time(d.value("AppearanceTime")).unwrap_or_default(),
        lifetime: time(d.value("LeaveTime")).unwrap_or_default(),
        appearance: ["AppearanceStartPosition", "AppearanceEndPosition"]
            .map(|k| TrackDistance(d.num(k).unwrap_or_default())),
        stops,
    })
}

impl ScriptedService {
    /// Resolve train.ai/train.dat and its consist (train.xml, extensions.cfg,
    /// or default consist), matching TrackFollowingObjectParser.cs.
    pub fn rolling_stock(
        &self,
    ) -> Result<(crate::train::TrainDat, crate::train::Consist), FormatError> {
        use crate::{
            train::{read_extensions_cfg, read_train_dat},
            vfs::AssetVfs,
        };
        let fs = AssetVfs::new(&self.directory)?;
        let file = |name| fs.file(Path::new("."), name).map(|v| v.0);
        let path = match file("train.ai") {
            Ok(p) if p.is_file() => p,
            _ => file("train.dat")?,
        };
        let dat = read_train_dat(&path, None)?;
        let xml = file("train.xml")?;
        if xml.is_file() {
            let mut consist = dat.consist()?;
            if consist.apply_train_xml(&xml, dat.cab.car).is_ok() {
                return Ok((dat, consist));
            }
        }
        let ext = file("extensions.cfg")?;
        let consist = if ext.is_file() {
            read_extensions_cfg(&ext, None, &dat)?
        } else {
            dat.consist()?
        };
        Ok((dat, consist))
    }

    /// Resolve the same rolling stock for both occupancy and drawing.
    pub fn consist(&self) -> Result<crate::train::Consist, FormatError> {
        self.rolling_stock().map(|(_, consist)| consist)
    }
}
