//! Plugins/Route.CsvRw/XML/{StationXml,MarkerScript}.cs and Formats.OpenBve/Block.cs.
//! Asset paths are resolved relative to the XML rather than the route.
use super::{
    Command, RequestStop, SafetySystem, Side, Station, StationType, StopMode, TrackDistance, time,
};
use crate::{FormatError, encoding::read_text, numeric::number, vfs::combine_file};
use roxmltree::{Document, Node};
use std::path::Path;

/// RouteManager2/SignalManager/SignalObject.Compatability.cs. Each signal
/// lists the inclusive upper aspect of each state, in declaration order.
#[derive(Debug)]
pub struct CompatibilitySignals {
    pub heads: Vec<Vec<(i32, String)>>,
    pub post: String,
}

pub fn read_compatibility_signals(path: &Path) -> Result<CompatibilitySignals, FormatError> {
    let source = read_text(path, None)?;
    let doc = Document::parse(&source.text).map_err(|e| {
        FormatError::parse(
            path,
            e.pos().row as usize,
            e.pos().col as usize,
            e.to_string(),
        )
    })?;
    let set = doc
        .root_element()
        .child("CompatibilitySignals")
        .ok_or_else(|| FormatError::parse(path, 1, 1, "missing CompatibilitySignals"))?;
    let mut heads = Vec::new();
    for signal in set.children().filter(|node| node.has_tag_name("Signal")) {
        let mut states = Vec::new();
        for aspect in signal.children().filter(|node| node.has_tag_name("Aspect")) {
            let number = aspect
                .attribute("Number")
                .and_then(|v| v.trim().parse().ok())
                .ok_or_else(|| {
                    FormatError::parse(
                        path,
                        doc.text_pos_at(aspect.range().start).row as usize,
                        1,
                        "invalid signal aspect number",
                    )
                })?;
            states.push((number, aspect.text().unwrap_or_default().trim().to_owned()));
        }
        heads.push(states);
    }
    let post = match set.value("SignalPost") {
        "" => r"Japanese\signal_post.csv",
        file => file,
    };
    Ok(CompatibilitySignals {
        heads,
        post: post.to_owned(),
    })
}

#[derive(Debug, Clone)]
pub struct Marker {
    pub start: f64,
    pub end: f64,
    /// On-time message or texture path.
    pub text: String,
    pub color: String,
    pub image: bool,
    pub script: Option<MarkerScript>,
}

#[derive(Debug, Clone)]
pub struct MarkerScript {
    pub early: Option<MarkerVariant>,
    pub late: Option<MarkerVariant>,
    pub timeout: Option<f64>,
    pub trains: Vec<String>,
    pub size: Option<[f64; 2]>,
}

#[derive(Debug, Clone)]
pub struct MarkerVariant {
    pub time: f64,
    pub text: String,
    pub color: String,
}

fn read<T>(
    root: &Path,
    c: &Command,
    parse: impl FnOnce(Node<'_, '_>, &Path) -> Result<T, FormatError>,
) -> Result<T, FormatError> {
    let path = combine_file(root, c.arg(0))?.0;
    let source = read_text(&path, None)?;
    let document = Document::parse(&source.text).map_err(|e| {
        FormatError::parse(
            &path,
            e.pos().row as usize,
            e.pos().col as usize,
            e.to_string(),
        )
    })?;
    let node = document.root_element();
    if node.tag_name().name() != "openBVE" {
        return Err(FormatError::parse(path, 1, 1, "missing openBVE root"));
    }
    parse(node, path.parent().unwrap_or(root))
}

trait Fields<'a>: Sized {
    fn child(self, key: &str) -> Option<Self>;
    fn value(self, key: &str) -> &'a str;
    fn num(self, key: &str) -> Option<f64>;
    fn int(self, key: &str) -> Option<i32>;
    fn flag(self, key: &str) -> bool;
}

impl<'a, 'input: 'a> Fields<'a> for Node<'a, 'input> {
    fn child(self, key: &str) -> Option<Self> {
        self.children()
            .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(key))
    }
    fn value(self, key: &str) -> &'a str {
        self.child(key)
            .and_then(|v| v.text())
            .unwrap_or_default()
            .trim()
    }
    fn num(self, key: &str) -> Option<f64> {
        number(self.value(key))
    }
    fn int(self, key: &str) -> Option<i32> {
        self.num(key)
            .filter(|v| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(v))
            .map(|v| v.round_ties_even() as i32)
    }
    fn flag(self, key: &str) -> bool {
        let v = self.value(key);
        v == "1" || v.eq_ignore_ascii_case("true")
    }
}

fn asset(base: &Path, name: &str) -> Result<String, FormatError> {
    if name.is_empty() {
        return Ok(String::new());
    }
    Ok(combine_file(base, name)?.0.to_string_lossy().into_owned())
}

fn sound(node: Node<'_, '_>, base: &Path, key: &str) -> Result<(String, f64), FormatError> {
    if let Some(block) = node
        .child(key)
        .filter(|v| v.first_element_child().is_some())
    {
        Ok((
            asset(base, block.value("filename"))?,
            block.num("radius").unwrap_or(30.),
        ))
    } else {
        Ok((asset(base, node.value(key))?, 30.))
    }
}

fn request_stop(block: Node<'_, '_>, position: f64) -> RequestStop {
    let phases = ["early", "ontime", "late"];
    let messages = |key: &str| {
        let Some(msg) = block.child(key) else {
            return Default::default();
        };
        let text = msg.value("text");
        phases.map(|phase| {
            if text.is_empty() {
                msg.value(phase)
            } else {
                text
            }
            .to_owned()
        })
    };
    let probability = block.child("probability");
    let probabilities = std::array::from_fn(|i| {
        probability
            .and_then(|p| p.int(phases[i]))
            .unwrap_or([0, 75, 0][i])
    });
    RequestStop {
        position: TrackDistance(position - block.num("distance").unwrap_or_default().abs()),
        early: time(block.value("earlytime")),
        late: time(block.value("latetime")),
        probabilities,
        max_cars: block.int("maxcars").unwrap_or_default().max(0),
        full_speed: matches!(
            block.value("aibehaviour").to_ascii_lowercase().as_str(),
            "fullspeed" | "0"
        ),
        stop_messages: messages("stopmessage"),
        pass_messages: messages("passmessage"),
    }
}

pub(super) fn station(
    root: &Path,
    c: &Command,
    previous: Option<i32>,
) -> Result<Station, FormatError> {
    read(root, c, |doc, base| {
        let node = doc
            .child("station")
            .ok_or_else(|| FormatError::Invalid(format!("missing Station in {}", c.arg(0))))?;
        let request = node.child("requeststop");
        let kind = if request.is_some() {
            StationType::Request
        } else if let Some(index) = node.int("jumpindex").filter(|v| *v >= 0) {
            StationType::Jump(index)
        } else {
            match node.value("type").to_ascii_lowercase().as_str() {
                "c" | "changeends" => StationType::ChangeEnds,
                "j" | "jump" => StationType::Jump(0),
                "t" | "terminal" => StationType::Terminal,
                _ => StationType::Normal,
            }
        };
        let stop_mode = if request.is_some_and(|r| r.flag("playeronly")) {
            StopMode::PlayerRequest
        } else {
            StopMode::AllStop
        };
        let (mut arrival_sound, arrival_radius) = sound(node, base, "arrivalsound")?;
        let (mut departure_sound, departure_radius) = sound(node, base, "departuresound")?;
        // StationXml.cs registers scalar DepartureSound into the arrival slot.
        // Nested <DepartureSound><Filename> uses the departure slot.
        if node
            .child("departuresound")
            .is_some_and(|n| n.first_element_child().is_none())
            && !departure_sound.is_empty()
        {
            arrival_sound = std::mem::take(&mut departure_sound);
        }
        Ok(Station {
            name: node.value("name").to_owned(),
            position: TrackDistance(c.position),
            arrival: time(node.value("arrivaltime")),
            departure: time(node.value("departuretime")),
            kind,
            stop_mode,
            dummy: false,
            pass_alarm: node.flag("passalarm"),
            doors: if node.value("doors").is_empty() {
                Side::None
            } else {
                Side::parse(node.value("doors"), false)
            },
            force_stop: node.flag("forcedredsignal"),
            system: if matches!(
                node.value("system").to_ascii_lowercase().as_str(),
                "1" | "atc"
            ) {
                SafetySystem::Atc
            } else {
                SafetySystem::Ats
            },
            arrival_sound,
            arrival_radius,
            departure_sound,
            departure_radius,
            dwell: node
                .num("stopduration")
                .filter(|v| *v > 5. && *v <= 3600.)
                .unwrap_or(15.),
            passenger_ratio: node.num("passengerratio").unwrap_or_default().max(0.) * 0.01,
            timetable: match node.int("timetableindex") {
                Some(-1) => previous,
                v => v.filter(|i| *i >= 0),
            },
            reopen: node.num("reopendoor").unwrap_or_default().max(0.) * 0.01,
            reopen_limit: node.int("reopenstationlimit").unwrap_or_default().max(0),
            interference: node.num("interferenceindoor").unwrap_or_default().max(0.),
            max_interference: node
                .int("maxinterferingobjectrate")
                .filter(|v| (0..100).contains(v))
                .unwrap_or_default(),
            stops: Vec::new(),
            request: request.map(|r| request_stop(r, c.position)),
        })
    })
}

fn color(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "1" | "black" => "black",
        "2" | "gray" => "gray",
        "4" | "red" => "red",
        "5" | "orange" => "orange",
        "6" | "green" => "green",
        "7" | "blue" => "blue",
        "8" | "magenta" => "magenta",
        _ => "white",
    }
    .to_owned()
}

pub(super) fn marker(root: &Path, c: &Command) -> Result<Marker, FormatError> {
    read(root, c, |doc, base| {
        let node = doc
            .children()
            .filter(Node::is_element)
            .rfind(|n| {
                matches!(
                    n.tag_name().name().to_ascii_lowercase().as_str(),
                    "textmarker" | "imagemarker"
                )
            })
            .ok_or_else(|| FormatError::Invalid(format!("missing marker in {}", c.arg(0))))?;
        let image = node.tag_name().name().eq_ignore_ascii_case("imagemarker");
        let timeout = node.num("timeout");
        let (start, end) = match node.num("distance") {
            // MarkerScript.cs overwrites the end before subtracting it.
            Some(d) if d < 0. => (0., c.position),
            Some(d) => (c.position, c.position + d),
            None if timeout.is_some() => (c.position, f64::INFINITY),
            None => {
                return Err(FormatError::Invalid(format!(
                    "missing timeout and distance in {}",
                    c.arg(0)
                )));
            }
        };
        let message = |block: Node<'_, '_>| {
            if image {
                let filename = block.value("texture");
                asset(
                    base,
                    if filename.is_empty() {
                        block.value("image")
                    } else {
                        filename
                    },
                )
            } else {
                Ok(block.value("text").to_owned())
            }
        };
        let variant = |phase: &str| -> Result<Option<MarkerVariant>, FormatError> {
            let Some(v) = node.child(phase) else {
                return Ok(None);
            };
            let Some(time) = time(v.value("time")) else {
                return Ok(None);
            };
            let text = message(v)?;
            Ok((!text.is_empty()).then(|| MarkerVariant {
                time,
                text,
                color: color(v.value("color")),
            }))
        };
        let script = MarkerScript {
            timeout,
            early: variant("early")?,
            late: variant("late")?,
            trains: node
                .value("trains")
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect(),
            size: node
                .value("size")
                .split_once(',')
                .filter(|_| image)
                .and_then(|(a, b)| Some([number(a)?, number(b)?])),
        };
        let on_time = node.child("ontime");
        Ok(Marker {
            start,
            end,
            image,
            script: Some(script),
            text: on_time.map(message).transpose()?.unwrap_or_default(),
            color: color(on_time.map_or("", |v| v.value("color"))),
        })
    })
}

// Route.CsvRw/XML/DynamicLight.cs and DynamicBackground.cs. Preserve the
// resolved file names so the host can register textures and models later.
#[derive(Debug, Clone, Copy)]
pub struct LightFrame {
    pub time: f64,
    pub cab: f64,
    pub lighting: super::Lighting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    None,
    FadeIn,
    FadeOut,
}

#[derive(Debug)]
pub enum SkyAsset {
    Texture(String),
    Object(String),
}

#[derive(Debug)]
pub struct BackgroundFrame {
    pub asset: SkyAsset,
    pub time: f64,
    pub repetitions: f64,
    pub transition_seconds: f64,
    pub mode: Transition,
    pub fog_distance: Option<f64>,
}

fn components<T: std::str::FromStr, const N: usize>(v: &str) -> Option<[T; N]> {
    v.split(',')
        .map(|s| s.trim().parse())
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .try_into()
        .ok()
}

fn rgb(v: &str) -> Option<[u8; 3]> {
    if let Some(hex) = v.strip_prefix('#')
        && hex.len() == 6
    {
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        return Some([r, g, b]);
    }
    components(v)
}

pub(super) fn lights(root: &Path, c: &Command) -> Result<Vec<LightFrame>, FormatError> {
    read(root, c, |node, _| {
        let mut frames = Vec::new();
        for n in node
            .children()
            .filter(|n| n.tag_name().name().eq_ignore_ascii_case("Brightness"))
        {
            let timestamp = time(n.value("Time"));
            let ambient = rgb(n.value("AmbientLight"));
            let directional = rgb(n.value("DirectionalLight"));
            let direction = components(n.value("LightDirection"))
                .map(|xyz| -glam::DVec3::from_array(xyz))
                .or_else(|| {
                    let [theta, phi] = components(n.value("SphericalLightDirection"))?;
                    Some(super::Lighting::spherical(theta, phi))
                });
            let brightness = n.num("CabLighting");
            let cab = brightness.filter(|v| (0.0..=255.).contains(v));
            if timestamp.is_none()
                && ambient.is_none()
                && directional.is_none()
                && direction.is_none()
                && cab.is_none()
            {
                continue;
            }
            frames.push(LightFrame {
                time: timestamp.unwrap_or_default(),
                cab: cab.unwrap_or(if brightness.is_some() { 255. } else { 0. }),
                lighting: super::Lighting {
                    ambient,
                    directional,
                    direction,
                    dynamic: None,
                },
            });
        }
        frames.sort_by(|a, b| a.time.total_cmp(&b.time));
        frames.dedup_by(|a, b| a.time == b.time);
        if frames.is_empty() {
            return Err(FormatError::Invalid("no dynamic lighting entries".into()));
        }
        Ok(frames)
    })
}

pub(super) fn backgrounds(root: &Path, c: &Command) -> Result<Vec<BackgroundFrame>, FormatError> {
    read(root, c, |node, base| {
        let mut frames = Vec::new();
        for n in node
            .children()
            .filter(|n| n.tag_name().name().eq_ignore_ascii_case("Background"))
        {
            let object = n.value("Object");
            let texture = n.value("Texture");
            let source = if !object.is_empty() {
                SkyAsset::Object(asset(base, object)?)
            } else if !texture.is_empty() {
                SkyAsset::Texture(asset(base, texture)?)
            } else {
                continue;
            };
            let frame = BackgroundFrame {
                asset: source,
                time: time(n.value("Time")).unwrap_or(-1.),
                repetitions: n.num("Repetitions").unwrap_or(6.),
                transition_seconds: n.num("TransitionTime").unwrap_or(0.8),
                mode: match n.value("Mode").to_ascii_lowercase().as_str() {
                    "none" | "0" => Transition::None,
                    "fadeout" | "2" => Transition::FadeOut,
                    _ => Transition::FadeIn,
                },
                fog_distance: n.num("FogDistance"),
            };
            if !object.is_empty() {
                return Ok(vec![frame]);
            }
            frames.push(frame);
        }
        if frames.is_empty() {
            return Err(FormatError::Invalid("no background entries".into()));
        }
        frames.sort_by(|a, b| a.time.total_cmp(&b.time));
        Ok(frames)
    })
}
