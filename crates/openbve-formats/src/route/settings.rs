//! Route.CsvRw/Namespaces/NonTrack and CsvRwRouteParser.PreprocessOptions.
//! Resource names are BVE virtual paths. Loading them belongs to the host.
use super::*;
const KMH: f64 = 0.277777777777778;
#[derive(Debug)]
pub struct Background {
    pub frames: Vec<BackgroundFrame>,
    pub file: String,
    pub repetitions: i32,
    pub keep_aspect: bool,
}
impl Default for Background {
    fn default() -> Self {
        Self {
            file: String::new(),
            frames: Vec::new(),
            repetitions: 6,
            keep_aspect: false,
        }
    }
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Lighting {
    pub ambient: Option<[u8; 3]>,
    pub directional: Option<[u8; 3]>,
    pub direction: Option<DVec3>,
    pub dynamic: Option<i32>,
}
impl Lighting {
    pub(super) fn spherical(theta: f64, phi: f64) -> DVec3 {
        let (s, t) = theta.to_radians().sin_cos();
        let (p, q) = phi.to_radians().sin_cos();
        DVec3::new(-t * p, s, -t * q)
    }
    pub(super) fn change(&mut self, c: &Command, key: &str) {
        match key {
            "ambientlight" => self.ambient = Some(c.color(0, 255)),
            "directionallight" => self.directional = Some(c.color(0, 255)),
            "lightdirection" => {
                self.direction = Some(Self::spherical(c.num(0, 60.), c.num(1, -26.565051177078)));
            }
            _ => self.dynamic = Some(c.int(0, 0)),
        }
    }
}
#[derive(Debug)]
pub struct SignalModel {
    pub file: String,
    pub glow: Option<String>,
    pub animated: bool,
}
#[derive(Debug, Default)]
pub struct Settings {
    pub config: TrackConfig,
    pub units: Vec<f64>,
    pub speed_unit: f64,
    pub signed_cant: bool,
    pub value_sections: bool,
    pub fog_transition: bool,
    pub hacks: bool,
    pub compatible_transparency: bool,
    pub visibility: i32,
    pub x_parser: i32,
    pub obj_parser: i32,
    pub comment: String,
    pub image: String,
    pub briefing: String,
    pub loading_screen: String,
    pub timetable: String,
    pub developer: String,
    pub change: Option<i32>,
    pub viewpoint: String,
    pub display_speed: Option<(String, f64)>,
    pub start_time: Option<f64>,
    pub gravity: Option<f64>,
    pub elevation: Option<f64>,
    pub kelvin: Option<f64>,
    pub pressure_pa: Option<f64>,
    pub lighting: Lighting,
    pub dynamic_light: String,
    /// The route-wide set uses i32::MAX, as in Route.DynamicLight.
    pub light_sets: Map<i32, Vec<LightFrame>>,
    pub scripted_trains: Vec<String>,
    pub services: Vec<ScriptedService>,
    pub train: String,
    pub download: String,
    pub destination: i32,
    pub intervals: Vec<f64>,
    pub ai_speed: f64,
    pub run: Map<i32, i32>,
    pub flange: Map<i32, i32>,
    pub timetable_day: Map<i32, String>,
    pub timetable_night: Map<i32, String>,
    pub backgrounds: Map<i32, Background>,
    pub structures: Map<(String, i32, i32), String>,
    pub compatibility_signals: String,
    pub signals: Map<i32, SignalModel>,
    pub signal_speeds: Map<i32, f64>,
    pub ground_cycles: Map<i32, Vec<i32>>,
    pub rail_cycles: Map<i32, Vec<i32>>,
}
impl Settings {
    pub(super) fn read(
        commands: &[Command],
        units: Vec<f64>,
        root: &Path,
        objects: &Path,
        warnings: &mut Vec<DiagnosticWarning>,
    ) -> Self {
        // Default compatibility signal set, assets/Compatibility/Signals/Japanese.xml.
        let mut s = Self {
            units,
            // OpenBveApi/System/BaseOptions.cs InitialDestination.
            destination: -1,
            speed_unit: KMH,
            ai_speed: f64::INFINITY,
            signal_speeds: [0., 25., 55., 75., f64::INFINITY, f64::INFINITY]
                .into_iter()
                .enumerate()
                .map(|(i, v)| (i as i32, v * KMH))
                .collect(),
            ..Self::default()
        };
        for c in commands {
            match c.name.as_str() {
                "options.unitofspeed" => {
                    let unit = c.num(0, 1.);
                    s.speed_unit = if unit > 0. { unit * KMH } else { KMH };
                }
                "options.enablebvetshacks" | "options.enablehacks" => s.hacks = c.int(0, 0) == 1,
                _ => {}
            }
        }
        for c in commands {
            let key = c.name.as_str();
            if key.starts_with("track.") {
                continue;
            }
            let i = c.indices.first().copied().unwrap_or(0);
            let j = c.indices.get(1).copied().unwrap_or(0);
            let v = c.arg(0);
            let n = c.int(0, 0);
            let x = c.num(0, 0.);
            match key {
                "options.unitoflength"
                | "options.unitofspeed"
                | "options.enablebvetshacks"
                | "options.enablehacks" => {}
                "options.compatibletransparencymode" => s.compatible_transparency = n == 1,
                "options.startingdirection" if c.args.len() == 2 => {
                    let dir = DVec2::new(x, c.num(1, 0.));
                    s.config.starting_direction = if dir == DVec2::ZERO { DVec2::Y } else { dir };
                }
                "options.blocklength" => {
                    s.config.interval = TrackDistance(c.length(0, &s.units, 25.))
                }
                "options.xparser" if (0..=3).contains(&n) => s.x_parser = n,
                "options.objparser" if (0..=2).contains(&n) => s.obj_parser = n,
                "options.objectvisibility" if (0..=3).contains(&n) => s.visibility = n,
                "options.cantbehavior" if matches!(n, 0 | 1) => s.signed_cant = n == 1,
                "options.sectionbehavior" if matches!(n, 0 | 1) => s.value_sections = n == 1,
                "options.fogbehavior" if matches!(n, 0 | 1) => s.fog_transition = n == 1,
                "options.reversedirection" if matches!(n, 0 | 1) => {
                    s.config.direction = if n == 1 {
                        TrackDirection::Reverse
                    } else {
                        TrackDirection::Forwards
                    }
                }
                "route.developerid" => s.developer = v.into(),
                "route.comment" => s.comment = v.into(),
                "route.image" => s.image = v.into(),
                "route.briefing" => s.briefing = v.into(),
                "route.loadingscreen" => s.loading_screen = v.into(),
                "route.timetable" => s.timetable = v.into(),
                "route.change" => s.change = Some(if (-1..=1).contains(&n) { n } else { 0 }),
                "route.gauge" if x > 0. => s.config.gauge = RailGauge(x * 0.001),
                "route.signal" if i >= 0 && x >= 0. => {
                    s.signal_speeds.insert(i, x * s.speed_unit);
                }
                "route.accelerationduetogravity" if x > 0. => s.gravity = Some(x),
                "route.starttime" => s.start_time = time(v),
                "route.displayspeed" => s.display_speed = Some((v.into(), c.num(1, 0.))),
                "route.elevation" => s.elevation = Some(c.length(0, &s.units, 0.)),
                "route.temperature" if x > -273.15 && x < 100. => s.kelvin = Some(x + 273.15),
                "route.pressure" if x > 0. && x < 120. => s.pressure_pa = Some(x * 1000.),
                "route.ambientlight" | "route.directionallight" | "route.lightdirection"
                    if s.dynamic_light.is_empty() =>
                {
                    s.lighting.change(c, &key[6..])
                }
                "route.dynamiclight" | "structure.dynamiclight" => {
                    let global = key == "route.dynamiclight";
                    let index = if global { i32::MAX } else { i };
                    if !global {
                        s.structures.insert(("dynamiclight".into(), i, j), v.into());
                    }
                    let dir = if !global
                        && !crate::vfs::combine_file(root, v).is_ok_and(|p| p.0.is_file())
                    {
                        objects.parent().unwrap_or(objects)
                    } else {
                        root
                    };
                    match xml::lights(dir, c) {
                        Ok(frames) => {
                            if global {
                                s.dynamic_light = v.into();
                                s.lighting.dynamic = Some(index);
                            }
                            s.light_sets.insert(index, frames);
                        }
                        Err(e) => warnings.push(c.warning(&e.to_string())),
                    }
                }
                "route.initialviewpoint" => s.viewpoint = v.into(),
                "route.tfoxml" => {
                    s.scripted_trains.push(v.into());
                    match xml::service(root, objects, c) {
                        Ok(service) => s.services.push(service),
                        Err(e) => warnings.push(c.warning(&format!("{v}: {e}"))),
                    }
                }
                "train.interval" => {
                    let mut values: Vec<_> = c
                        .args
                        .iter()
                        .filter_map(|a| number(a))
                        .filter(|t| *t != 0. && (!s.hacks || t.abs() <= 43200.))
                        .map(|t| {
                            if s.hacks && t.abs() < 120. {
                                t.signum() * 120.
                            } else {
                                t
                            }
                        })
                        .collect();
                    values.sort_by(f64::total_cmp);
                    if !values.is_empty() {
                        s.intervals = values;
                    }
                }
                "train.velocity" => s.ai_speed = s.speed(x),
                "train.folder" | "train.file" => s.train = v.into(),
                "train.downloadlocation" => s.download = v.into(),
                "train.destination" => s.destination = n,
                "train.run" | "train.rail" => {
                    s.run.insert(i, n.max(0));
                }
                "train.flange" => {
                    s.flange.insert(i, n.max(0));
                }
                "train.timetableday" => {
                    s.timetable_day.insert(i, v.into());
                }
                "train.timetablenight" => {
                    s.timetable_night.insert(i, v.into());
                }
                "cycle.ground" | "cycle.rail" if !c.args.is_empty() => {
                    let cycles = if key == "cycle.rail" {
                        &mut s.rail_cycles
                    } else {
                        &mut s.ground_cycles
                    };
                    cycles.insert(i, (0..c.args.len()).map(|k| c.int(k, 0).max(0)).collect());
                }
                "signal" | "signal.signal" => {
                    let animated = v.to_ascii_lowercase().ends_with(".animated");
                    s.signals.insert(
                        i,
                        SignalModel {
                            file: v.into(),
                            animated,
                            glow: (!animated && !c.arg(1).is_empty()).then(|| c.arg(1).into()),
                        },
                    );
                }
                "structure.background" | "structure.back" => {
                    let bg = s.backgrounds.entry(i).or_default();
                    bg.file = v.into();
                    bg.frames.clear();
                    if v.to_ascii_lowercase().ends_with(".xml") {
                        match xml::backgrounds(objects, c) {
                            Ok(frames) => bg.frames = frames,
                            Err(e) => warnings.push(c.warning(&e.to_string())),
                        }
                    }
                }
                "structure.backgroundx" | "structure.backx" if n != 0 => {
                    s.backgrounds.entry(i).or_default().repetitions = n
                }
                "structure.backgroundaspect" | "structure.backaspect" => {
                    s.backgrounds.entry(i).or_default().keep_aspect = n == 1
                }
                _ if key.starts_with("structure.") => {
                    let mut kind = &key[10..];
                    if kind == "object" {
                        kind = "freeobj";
                    }
                    if !matches!(
                        kind,
                        "rail"
                            | "beacon"
                            | "pole"
                            | "ground"
                            | "walll"
                            | "wallr"
                            | "dikel"
                            | "diker"
                            | "forml"
                            | "formr"
                            | "formcl"
                            | "formcr"
                            | "roofl"
                            | "roofr"
                            | "roofcl"
                            | "roofcr"
                            | "crackl"
                            | "crackr"
                            | "freeobj"
                            | "weather"
                    ) {
                        warnings.push(c.warning("unknown structure type"));
                    }
                    let index = if kind.starts_with("roof") && i == 0 {
                        1
                    } else {
                        i
                    };
                    s.structures.insert((kind.into(), index, j), v.into());
                }
                // A bare annotation such as 40050;;KAT has no namespace. C# passes
                // it to ParseSignalCommand, which only acts on "signal". Retain
                // the source token without treating its prefix as a new position.
                _ if c.args.is_empty()
                    && c.indices.is_empty()
                    && !key.contains('.')
                    && key.split_once(";;").is_some_and(|(position, label)| {
                        position.parse::<u64>().is_ok() && !label.is_empty()
                    }) => {}
                _ => warnings.push(c.warning("invalid or unsupported setting")),
            }
        }
        s
    }
    pub(super) fn speed(&self, value: f64) -> f64 {
        if value <= 0. {
            f64::INFINITY
        } else {
            value * self.speed_unit
        }
    }
}
