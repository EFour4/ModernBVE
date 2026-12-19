//! Plugins/Train.OpenBve/Sound/SoundCfg.{Base,Ats,Bve2,Bve4}.cs.
use super::{Block, blocks, normalize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SoundGroup {
    Run,
    Flange,
    Motor,
    Switch,
    Brake,
    Compressor,
    Suspension,
    Horn,
    Door,
    Ats,
    Buzzer,
    PilotLamp,
    BrakeHandle,
    MasterController,
    Reverser,
    Breaker,
    Others,
    RequestStop,
    Touch,
    Windscreen,
}
use SoundGroup::*;
impl SoundGroup {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "run" => Run,
            "flange" => Flange,
            "motor" => Motor,
            "switch" => Switch,
            "brake" => Brake,
            "compressor" => Compressor,
            "spring" | "suspension" => Suspension,
            "horn" => Horn,
            "door" => Door,
            "ats" | "plugin" => Ats,
            "buzzer" => Buzzer,
            "pilotlamp" => PilotLamp,
            "brakehandle" => BrakeHandle,
            "mastercontroller" | "powerhandle" => MasterController,
            "reverser" | "reverserhandle" => Reverser,
            "breaker" => Breaker,
            "others" => Others,
            "requeststop" => RequestStop,
            "touch" => Touch,
            "windscreen" => Windscreen,
            _ => return None,
        })
    }
    fn accepts(self, key: &str) -> bool {
        let keys = match self {
            Run | Flange | Motor | Switch | Ats | Touch => return key.parse::<u32>().is_ok(),
            Brake => "bcreleasehigh bcrelease bcreleasefull emergency emergencyrelease bpdecomp",
            Compressor => "attack loop release",
            Suspension => "left right",
            Horn => {
                "primary primarystart primaryloop primaryend secondary secondarystart secondaryloop secondaryend music musicstart musicloop musicend"
            }
            Door => "openleft openright closeleft closeright",
            Buzzer => "correct",
            PilotLamp | Reverser | Breaker => "on off",
            BrakeHandle => "apply applyfast release releasefast min max",
            MasterController => "up upfast down downfast min max",
            Others => "noise shoe halt",
            RequestStop => "stop pass ignored",
            Windscreen => "raindrop wetwipe drywipe switch",
        };
        keys.split_whitespace().any(|k| k == key)
    }
}
#[derive(Clone, Debug)]
pub struct SoundBank {
    pub bve2: bool,
    pub files: BTreeMap<SoundGroup, BTreeMap<String, String>>,
    pub blocks: Vec<Block>,
    pub warnings: Vec<String>,
}
/// Car-local positions in metres. Axles are front then rear.
#[derive(Clone, Copy, Debug)]
pub struct SoundLayout {
    pub driver: [f64; 3],
    pub length: f64,
    pub axles: [f64; 2],
}

impl SoundBank {
    fn new(bve2: bool) -> Self {
        let mut bank = Self {
            bve2,
            files: BTreeMap::new(),
            blocks: Vec::new(),
            warnings: Vec::new(),
        };
        for (i, name) in [
            "ats.wav",
            "atscnt.wav",
            "ding.wav",
            "toats.wav",
            "toatc.wav",
            "eb.wav",
        ]
        .into_iter()
        .enumerate()
        {
            bank.files
                .entry(Ats)
                .or_default()
                .insert(i.to_string(), name.into());
        }
        bank
    }
    pub fn file(&self, group: SoundGroup, key: &str) -> Option<&str> {
        let table = self.files.get(&group)?;
        let key = normalize(key);
        table
            .get(&key)
            .or_else(|| {
                (group == Horn)
                    .then(|| table.get(&format!("{key}loop")))
                    .flatten()
            })
            .map(String::as_str)
    }
    /// Radius of full volume in metres. Switch sounds play on both axles.
    pub fn radius(&self, group: SoundGroup, key: &str) -> f64 {
        let key = normalize(key);
        match group {
            Horn if self.bve2 => 5.,
            Horn if !key.starts_with("music") => 30.,
            Brake if key.starts_with("emergency") => 10.,
            Brake | Switch | Suspension | Door | Breaker => 5.,
            Others if key == "halt" => 2.,
            Run | Flange | Motor | Compressor | Others | RequestStop | Horn => 10.,
            _ => 2.,
        }
    }
    pub fn positions(&self, group: SoundGroup, key: &str, layout: SoundLayout) -> Vec<[f64; 3]> {
        let key = normalize(key);
        let [x, y, z] = layout.driver;
        let panel = [x, y, z + 1.];
        let cab = [-x, y, z - 0.5];
        if group == Switch {
            return layout.axles.map(|z| [0., 0., z]).to_vec();
        }
        vec![match group {
            Door | Suspension if key.ends_with("left") => [-1.3, 0., 0.],
            Door | Suspension => [1.3, 0., 0.],
            Horn => [0., 0., 0.5 * layout.length],
            PilotLamp if self.bve2 => cab,
            Others if key == "halt" => {
                if self.bve2 {
                    cab
                } else {
                    panel
                }
            }
            Run | Flange | Motor | Brake | Compressor | Others => [0.; 3],
            _ => panel,
        }]
    }
}
pub fn parse_sound(source: &str) -> SoundBank {
    let mut bank = SoundBank::new(false);
    (bank.blocks, bank.warnings) = blocks(source, true);
    for block in &bank.blocks {
        let Some(group) = SoundGroup::parse(&block.section) else {
            bank.warnings.push(format!(
                "line {}: unknown section {}",
                block.line, block.section
            ));
            continue;
        };
        for (key, value) in &block.values {
            if !group.accepts(key) || value.is_empty() {
                bank.warnings.push(format!(
                    "line {}: invalid {:?} entry {key}",
                    block.line, group
                ));
                continue;
            }
            bank.files
                .entry(group)
                .or_default()
                .insert(key.clone(), value.clone());
        }
    }
    bank
}

/// Build the conventional BVE2 table from available filenames, preserving
/// actual case and preferring the more specific door and horn recordings.
pub fn bve2_sounds<I: IntoIterator<Item = impl AsRef<str>>>(names: I) -> SoundBank {
    let names: BTreeMap<_, _> = names
        .into_iter()
        .map(|n| (n.as_ref().to_ascii_lowercase(), n.as_ref().to_owned()))
        .collect();
    let mut bank = SoundBank::new(true);
    for (group, key, candidates) in [
        (Buzzer, "correct", "adjust"),
        (Brake, "bpdecomp", "brake"),
        (Others, "halt", "halt"),
        (Horn, "primary", "klaxon0 klaxon"),
        (Horn, "secondary", "klaxon1"),
        (Horn, "music", "klaxon2"),
        (PilotLamp, "on", "leave"),
        (Brake, "bcrelease", "air"),
        (Brake, "bcreleasehigh", "airhigh"),
        (Brake, "bcreleasefull", "airzero"),
        (Compressor, "release", "cpend"),
        (Compressor, "loop", "cploop"),
        (Compressor, "attack", "cpstart"),
        (Door, "closeleft", "doorclsl doorcls"),
        (Door, "closeright", "doorclsr doorcls"),
        (Door, "openleft", "dooropnl dooropn"),
        (Door, "openright", "dooropnr dooropn"),
        (Brake, "emergency", "emrbrake"),
        (Others, "noise", "loop"),
        (Switch, "0", "point"),
        (Others, "shoe", "rub"),
        (Suspension, "left", "springl"),
        (Suspension, "right", "springr"),
    ] {
        if let Some(name) = candidates
            .split_whitespace()
            .find_map(|n| names.get(&format!("{n}.wav")))
        {
            bank.files
                .entry(group)
                .or_default()
                .insert(key.into(), name.clone());
        }
    }
    for (name, actual) in names {
        for (prefix, group) in [("run", Run), ("flange", Flange), ("motor", Motor)] {
            if let Some(index) = name
                .strip_prefix(prefix)
                .and_then(|n| n.strip_suffix(".wav"))
                .and_then(|n| n.parse::<u32>().ok())
            {
                bank.files
                    .entry(group)
                    .or_default()
                    .insert(index.to_string(), actual.clone());
                break;
            }
        }
    }
    bank
}

/// SoundCfg.Xml.cs uses named child blocks, except for indexed Sound lists.
pub(super) fn xml_bank(text: &str) -> Result<SoundBank, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| e.to_string())?;
    let root = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("CarSounds"))
        .ok_or("missing CarSounds")?;
    let mut bank = SoundBank::new(false);
    for section in root.children().filter(roxmltree::Node::is_element) {
        let tag = normalize(section.tag_name().name());
        let group = match tag.as_str() {
            "coupler" | "driversupervisiondevice" => continue, // Separate car-local readers.
            "loop" | "shoe" => Others,
            "switchfrontaxle" | "switchrearaxle" => Switch,
            _ => {
                if let Some(group) = SoundGroup::parse(&tag) {
                    group
                } else {
                    bank.warnings
                        .push(format!("unsupported sound.xml section {tag}"));
                    continue;
                }
            }
        };
        let mut block = Block {
            section: tag.clone(),
            line: doc.text_pos_at(section.range().start).row as usize,
            ..Block::default()
        };
        for item in section.descendants().filter(|n| n.has_tag_name("FileName")) {
            let Some(parent) = item.parent() else {
                continue;
            };
            let Some(file) = item.text().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let key = normalize(parent.tag_name().name());
            let key = match (group, key.as_str()) {
                (_, "sound") => parent
                    .children()
                    .find(|n| n.has_tag_name("Index"))
                    .and_then(|n| n.text())
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
                (Horn, "start" | "loop" | "end") => format!(
                    "{}{key}",
                    parent
                        .parent()
                        .map(|n| normalize(n.tag_name().name()))
                        .unwrap_or_default()
                ),
                (Brake, "release" | "releasehigh" | "releasefull") => format!("bc{key}"),
                (Brake, "application") => "bpdecomp".into(),
                (Buzzer, _) => "correct".into(),
                (Compressor, "start") => "attack".into(),
                (Compressor, "stop") => "release".into(),
                (MasterController, "minimum") => "min".into(),
                (MasterController, "maximum") => "max".into(),
                (Others, "loop") => "noise".into(),
                _ => key,
            };
            if group.accepts(&key) {
                block.values.insert(key.clone(), file.into());
                bank.files
                    .entry(group)
                    .or_default()
                    .insert(key, file.into());
            } else {
                bank.warnings
                    .push(format!("unsupported sound.xml entry {tag}/{key}"));
            }
        }
        bank.blocks.push(block);
    }
    Ok(bank)
}
