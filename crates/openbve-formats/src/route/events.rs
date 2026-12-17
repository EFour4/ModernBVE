//! Runtime event records (Route.CsvRw/Structures, ApplyRouteData).
use super::*;
#[derive(Debug)]
pub struct Point {
    pub position: TrackDistance,
    pub rail: RailId,
    pub pose: Pose,
    pub text: String,
}
impl Point {
    /// ApplyRouteData:842-865 converts the local offset and angles to
    /// primary track coordinates using this and the next rail joint.
    pub(super) fn resolve(&mut self, blocks: &[Block], config: TrackConfig) {
        let interval = config.interval.0;
        let index = (self.position.0 / interval + 0.001).floor() as usize;
        let i = index.saturating_sub(config.first_block.0);
        let Some(b) = blocks.get(i) else { return };
        let Some(rail) = b.rails.get(&self.rail) else {
            return;
        };
        let joint = rail.joint;
        self.pose.offset += joint.start;
        if let Some(next) = blocks.get(i + 1).and_then(|n| n.rails.get(&self.rail)) {
            let t = (self.position.0 - index as f64 * interval) / interval;
            self.pose.offset += t * (joint.end - joint.start);
            let g = b.geometry;
            let horizontal = interval / (1. + g.pitch * g.pitch).sqrt();
            let r = g.radius.abs();
            let chord = if r == 0. {
                horizontal
            } else {
                (2. * r * r * (1. - (horizontal / r).cos())).sqrt()
            };
            if chord > 0. {
                let delta = (next.joint.end - next.joint.start) / chord;
                self.pose.angles.x += delta.x.atan();
                self.pose.angles.y += delta.y.atan();
            }
        }
    }
}
#[derive(Debug)]
pub struct Section {
    pub position: TrackDistance,
    pub aspects: Vec<i32>,
    pub departure: Option<usize>,
    pub value_based: bool,
    pub permissive: bool,
    pub invisible: bool,
}
#[derive(Debug)]
pub enum Event {
    Brightness(f32),
    Fog {
        target: TrackDistance,
        fog: Option<Fog>,
    },
    Background(i32),
    Lighting(Lighting),
    StationStart(usize),
    StationEnd(usize),
    PassAlarm,
    RequestStop(usize),
    Section(i32),
    Transponder {
        kind: i32,
        section: i32,
        data: i32,
        model: i32,
        clip: bool,
        pose: Pose,
    },
    Limit {
        rail: RailId,
        speed: f64,
        direction: i32,
        course: i32,
    },
    Buffer {
        rail: RailId,
        affects_ai: bool,
    },
    MarkerStart(usize),
    MarkerEnd(usize),
    Sound {
        rail: RailId,
        file: String,
        speed: f64,
        offset: DVec2,
        all: bool,
        doppler: bool,
    },
    Microphone {
        offset: DVec2,
        back: f64,
        front: f64,
    },
    RailSound(i32),
    RailSounds {
        run: i32,
        flange: i32,
    },
    Horn {
        kind: i32,
        model: i32,
        once: bool,
        pose: Pose,
    },
    Destination {
        kind: i32,
        model: i32,
        next: i32,
        previous: i32,
        once: bool,
        pose: Pose,
    },
    Switch {
        rail: RailId,
        other: RailId,
        initial: RailId,
        fixed: bool,
        trailing: bool,
        spring: Option<bool>,
        name: String,
        tracks: [String; 2],
    },
    Pattern {
        id: i32,
        rail: RailId,
        interval: f64,
        span: f64,
        offset: DVec2,
        models: Vec<i32>,
    },
    PatternEnd(i32),
    PreTrain(f64),
    TrackEnd,
}
#[derive(Debug)]
pub struct PlacedEvent {
    /// Authored position, before any turn fitting.
    pub position: TrackDistance,
    /// Index into the primary track after subdivision and local distance in metres.
    pub element: BlockIndex,
    pub delta: f64,
    pub kind: Event,
}
impl PlacedEvent {
    pub(super) fn new(position: f64, kind: Event) -> Self {
        Self {
            position: TrackDistance(position),
            element: BlockIndex(0),
            delta: 0.,
            kind,
        }
    }
}
fn beacon(kind: i32, data: i32, section: i32) -> Event {
    Event::Transponder {
        kind,
        section,
        data,
        model: -1,
        clip: false,
        pose: Pose::default(),
    }
}
fn packed(speed: f64, distance: f64) -> i32 {
    let speed = speed.min(4095.).round_ties_even() as i32;
    let distance = (distance.round_ties_even() as i32).min(1048575);
    speed | (distance << 12)
}
impl Route {
    pub(super) fn distribute(&mut self) {
        let interval = self.settings.config.interval.0;
        let elements = self.track.elements();
        let start = elements[0].start.0;
        let end = start + interval * self.blocks.len() as f64;
        self.events
            .retain(|e| e.position.0 >= start && e.position.0 < end);
        self.events
            .sort_by(|a, b| a.position.0.total_cmp(&b.position.0));
        // Compatibility beacons are created before SmoothTurns (ApplyRouteData:1265).
        let mut atc = false;
        let mut extra = Vec::new();
        for e in &self.events {
            let p = e.position.0;
            let block = (p / interval).floor() * interval;
            let status = match e.kind {
                Event::StationStart(i) if !atc && self.stations[i].system == SafetySystem::Atc => {
                    atc = true;
                    Some([0, 1])
                }
                Event::StationStart(i) if atc && self.stations[i].system == SafetySystem::Ats => {
                    Some([2, 3])
                }
                Event::StationEnd(i) if atc && self.stations[i].system == SafetySystem::Atc => {
                    Some([1, 2])
                }
                Event::StationEnd(i) if atc && self.stations[i].system == SafetySystem::Ats => {
                    atc = false;
                    Some([3, 0])
                }
                Event::Limit {
                    speed,
                    rail: RailId(0),
                    ..
                } if atc => {
                    extra.push(PlacedEvent::new(
                        start,
                        beacon(-16777214, packed(speed * 3.6, p), 0),
                    ));
                    None
                }
                Event::Transponder {
                    kind: -16777201,
                    data,
                    ..
                } => {
                    extra.push(PlacedEvent::new(
                        start,
                        beacon(-16777213, packed(data.into(), p), 0),
                    ));
                    None
                }
                _ => None,
            };
            if let Some(pair) = status {
                for value in pair {
                    extra.push(PlacedEvent::new(block, beacon(-16777215, value, 0)));
                }
            }
        }
        self.events.extend(extra);
        self.events.push(PlacedEvent::new(end, Event::TrackEnd));
        // OpenBveApi/Routes/Track.cs SmoothTurns:403-418 moves events forward
        // on >= and keeps their original block-relative delta through fitting.
        let stride = (elements.len() - 1) / (self.blocks.len() - 1);
        for e in &mut self.events {
            let p = e.position.0;
            let block =
                (((p - start) / interval + 0.001).floor() as usize).min(self.blocks.len() - 1);
            let first = block * stride;
            let absolute = elements[first].start.0 + (p - (start + block as f64 * interval));
            let index = first
                + elements[first..]
                    .partition_point(|el| el.start.0 <= absolute)
                    .saturating_sub(1);
            e.element = BlockIndex(index);
            e.delta = absolute - elements[index].start.0;
        }
        self.events.sort_by(|a, b| {
            a.element
                .0
                .cmp(&b.element.0)
                .then_with(|| a.delta.total_cmp(&b.delta))
        });
    }
}
// Studio bve-core/src/route.rs implicit_signal_aspects plus compatibility
// object numbers from Track.cs. An omitted aspect defaults to -2.
fn signal(code: i32) -> (i32, Vec<i32>) {
    match code {
        1 | -1 => (4, vec![0, 2, 3]),
        2 => (0, vec![0, 2]),
        -2 => (1, vec![0, 4]),
        3 | -3 => (2, vec![0, 2, 4]),
        4 => (3, vec![0, 1, 2, 4]),
        5 => (5, vec![0, 1, 2, 3, 4]),
        -5 => (6, vec![0, 2, 3, 4, 5]),
        6 | -6 => (7, vec![0, 1, 2, 3, 4, 5]),
        _ => (4, vec![0, 2, 3, 4]),
    }
}
#[derive(Default)]
pub(super) struct Runtime {
    pub stations: Vec<Station>,
    pub events: Vec<PlacedEvent>,
    pub sections: Vec<Section>,
    pub points: Vec<Point>,
    pub markers: Vec<Marker>,
    pub warnings: Vec<DiagnosticWarning>,
    pub departure_used: bool,
}
pub(super) struct Context<'a> {
    pub settings: &'a Settings,
    pub rw: bool,
    pub root: &'a Path,
    pub objects: &'a Path,
    pub random: &'a mut ScriptRandom,
}
impl Runtime {
    fn section(&mut self, section: Section) -> Event {
        let mut section = section;
        if let Some(station) = self.stations.last()
            && station.force_stop
            && !self.departure_used
            && station.stops.last().is_some_and(|s| s.cars >= 0)
        {
            section.departure = self.stations.len().checked_sub(1);
            self.departure_used = true;
        }
        self.sections.push(section);
        Event::Section(self.sections.len() as i32)
    }
    pub(super) fn command(
        &mut self,
        c: &Command,
        b: &mut Block,
        base: f64,
        ctx: &mut Context<'_>,
    ) -> Result<(), FormatError> {
        let Some(k) = c.name.strip_prefix("track.") else {
            return Ok(());
        };
        let s = ctx.settings;
        match b.apply(k, c, s, ctx.rw) {
            Ok(true) => return Ok(()),
            Err(msg) => {
                self.warnings.push(c.warning(msg));
                return Ok(());
            }
            _ => {}
        }
        let mut p = c.position;
        let position = TrackDistance(p);
        let interval = s.config.interval.0;
        let a = c.int(0, 0);
        let d = c.int(1, 0);
        let f = c.int(2, 0);
        let current = self.sections.len() as i32;
        let len = |i| c.length(i, &s.units, 0.);
        let pose = |i| c.pose(i, s);
        let event = match k {
            "brightness" => Event::Brightness((c.num(0, 255.) as f32 / 255.).clamp(0., 1.)),
            "ambientlight" | "directionallight" | "lightdirection" | "dynamiclight" => {
                p = base;
                b.lighting.change(c, k);
                Event::Lighting(b.lighting)
            }
            "section" | "sections" | "sectionp" => {
                let value_based = s.value_sections || k == "sections";
                if c.args.is_empty() {
                    self.warnings.push(c.warning("missing section aspects"));
                    return Ok(());
                }
                let mut aspects = Vec::new();
                for (i, arg) in c.args.iter().enumerate() {
                    // Track.cs treats a dot followed by letters as a missing comma.
                    if let Some((value, tail)) = arg.split_once('.')
                        && tail.chars().any(char::is_alphabetic)
                    {
                        aspects.push(
                            number(value).map_or(-1, |x| (x.round_ties_even() as i32).max(-1)),
                        );
                        break;
                    }
                    aspects.push(c.int(i, -1).max(-1));
                }
                if value_based {
                    aspects.sort_unstable();
                }
                self.section(Section {
                    position,
                    aspects,
                    departure: None,
                    value_based,
                    permissive: k == "sectionp",
                    invisible: false,
                })
            }
            "signal" | "sig" | "sigf" | "relay" => {
                let mut pose = pose(if k == "relay" { 0 } else { 2 });
                let show = k == "sigf" || pose.offset.x != 0.;
                let post = show && pose.offset.y < 0.;
                if pose.offset.y < 0. {
                    pose.offset.y = 4.8;
                }
                let (model, section) = match k {
                    "relay" => (8, current + 1),
                    "sigf" => {
                        // Track.cs:563-575 distinguishes the nine built-in
                        // heads from an invalid custom signal reference.
                        if !s.signals.contains_key(&a) {
                            if !(0..9).contains(&a) {
                                self.warnings
                                    .push(c.warning(&format!("signal object {a} not loaded")));
                                return Ok(());
                            }
                            self.warnings.push(c.warning(&format!(
                                "using compatibility signal {a} because no custom signal was loaded"
                            )));
                        }
                        (a, current.saturating_add(d))
                    }
                    _ => {
                        let code = if a == 0 && (ctx.rw || s.hacks) {
                            -2
                        } else {
                            c.int(0, -2)
                        };
                        let (model, aspects) = signal(code);
                        let sec = self.section(Section {
                            position,
                            aspects,
                            departure: None,
                            value_based: true,
                            permissive: false,
                            invisible: !show,
                        });
                        self.events.push(PlacedEvent::new(p, sec));
                        (model, current + 1)
                    }
                };
                b.objects.push(Object::Signal {
                    position,
                    model,
                    section,
                    pose,
                    show,
                    post,
                    compatibility: k != "sigf" || !s.signals.contains_key(&a),
                });
                return Ok(());
            }
            "beacon" => Event::Transponder {
                kind: a,
                section: match f {
                    -1 => -1,
                    ..=-2 => current + 1,
                    _ => current.saturating_add(f),
                },
                data: c.int(3, 0),
                model: if s.structures.contains_key(&("beacon".into(), d, 0)) {
                    d
                } else {
                    -1
                },
                clip: false,
                pose: pose(4),
            },
            "transponder" | "tr" => Event::Transponder {
                kind: a,
                section: (current + 1).saturating_add(d.max(0)),
                data: f,
                model: -2,
                clip: true,
                pose: pose(3),
            },
            "atssn" | "atsp" => Event::Transponder {
                kind: if k == "atsp" { 3 } else { 0 },
                section: current + 1,
                data: 0,
                model: -2,
                clip: true,
                pose: Pose::default(),
            },
            "pattern" | "plimit" => {
                let speed = c.num(usize::from(k == "pattern"), 0.);
                beacon(
                    if k == "pattern" && a == 0 {
                        -16777201
                    } else {
                        -16777212
                    },
                    if speed == 0. {
                        i32::MAX
                    } else {
                        (speed * s.speed_unit * 3.6).round_ties_even() as i32
                    },
                    -1,
                )
            }
            "limit" | "raillimit" => {
                let i = usize::from(k == "raillimit");
                let speed = c.num(i, 0.);
                if i == 0 && speed < 0. {
                    self.warnings.push(c.warning("negative limit"));
                    return Ok(());
                }
                Event::Limit {
                    rail: RailId(if i == 0 { 0 } else { a }),
                    speed: s.speed(speed),
                    direction: c.int(i + 1, 0),
                    course: c.int(i + 2, 0),
                }
            }
            "stop" | "stoppos" | "railstop" => {
                if let Some(station) = self.stations.last_mut() {
                    station.stop(c, s, k == "railstop");
                } else {
                    self.warnings.push(c.warning("stop without a station"));
                }
                return Ok(());
            }
            "sta" | "station" | "stationxml" => {
                let previous = self.stations.last().and_then(|v| v.timetable).or_else(|| {
                    (s.timetable_day.contains_key(&0) || s.timetable_night.contains_key(&0))
                        .then_some(0)
                });
                let mut station = if k == "stationxml" {
                    xml::station(ctx.root, c, previous)?
                } else {
                    Station::parse(c, k == "station", previous, ctx.random)
                };
                let i = self.stations.len();
                if k != "stationxml"
                    && station.name.is_empty()
                    && matches!(station.stop_mode, StopMode::AllStop | StopMode::PlayerStop)
                {
                    if k == "station" && ctx.rw && station.force_stop {
                        station.dummy = true;
                        station.doors = Side::None;
                    } else if station.doors != Side::None {
                        station.name = format!("Station {}", i + 1);
                    }
                }
                if station.pass_alarm {
                    self.events.push(PlacedEvent::new(
                        base - (150. / interval).floor() * interval,
                        Event::PassAlarm,
                    ));
                }
                if let Some(req) = &station.request {
                    self.events
                        .push(PlacedEvent::new(req.position.0, Event::RequestStop(i)));
                }
                self.stations.push(station);
                self.departure_used = false;
                p = base;
                if s.config.direction == TrackDirection::Reverse {
                    Event::StationEnd(i)
                } else {
                    Event::StationStart(i)
                }
            }
            "marker" | "textmarker" => {
                let marker = if c.arg(0).to_ascii_lowercase().ends_with(".xml") {
                    xml::marker(ctx.objects, c)?
                } else {
                    let dist = c.length(1, &s.units, interval);
                    let start = p.min(p - dist).max(0.);
                    let end = p.max(p - dist).max(0.);
                    Marker {
                        start,
                        end: if end <= start { start + 0.01 } else { end },
                        text: c.arg(0).into(),
                        image: k == "marker",
                        color: c.arg(2).into(),
                        script: None,
                    }
                };
                let i = self.markers.len();
                self.events
                    .push(PlacedEvent::new(marker.start, Event::MarkerStart(i)));
                p = marker.end;
                self.markers.push(marker);
                Event::MarkerEnd(i)
            }
            "announce" | "announceall" | "railannounce" | "railannounceall" | "doppler"
            | "dopplerall" => {
                let i = usize::from(k.starts_with("rail"));
                let doppler = k.starts_with("doppler");
                Event::Sound {
                    rail: RailId(if i == 1 { a } else { 0 }),
                    file: c.arg(i).into(),
                    speed: if doppler {
                        -1.
                    } else {
                        c.num(i + 1, 0.) * s.speed_unit
                    },
                    offset: if doppler {
                        DVec2::new(len(1), len(2))
                    } else {
                        DVec2::ZERO
                    },
                    all: k.ends_with("all"),
                    doppler,
                }
            }
            "micsound" => Event::Microphone {
                offset: DVec2::new(len(0), len(1)),
                back: len(2).max(0.),
                front: len(3).max(0.),
            },
            "railsound" => Event::RailSound(a),
            "pretrain" => {
                if let Some(t) = time(c.arg(0)) {
                    Event::PreTrain(t)
                } else {
                    self.warnings.push(c.warning("invalid time"));
                    return Ok(());
                }
            }
            "poi" | "pointofinterest" => {
                self.points.push(Point {
                    position,
                    rail: RailId(a.max(0)),
                    pose: pose(1),
                    text: c.arg(6).into(),
                });
                return Ok(());
            }
            "hornblow" => Event::Horn {
                kind: a,
                model: d,
                once: f == 1,
                pose: pose(3),
            },
            "destination" => Event::Destination {
                kind: a,
                model: d,
                next: f,
                previous: c.int(3, 0),
                once: c.int(4, 0) == 1,
                pose: pose(5),
            },
            "buffer" | "railbuffer" => Event::Buffer {
                rail: RailId(if k == "buffer" { 0 } else { a }),
                affects_ai: k == "buffer" || d == 1,
            },
            "switch" | "switcht" | "playerpath" => {
                p = base;
                let fixed = k == "playerpath";
                // Track.cs rejects malformed switch indices rather than
                // silently attaching these points to the primary rail.
                if (0..2).any(|i| !c.arg(i).is_empty() && c.int(i, -1) < 0) {
                    self.warnings.push(c.warning("invalid switch rail index"));
                    return Ok(());
                }
                let mut initial = if fixed { d } else { c.int(2, a) };
                if !fixed && !c.arg(2).is_empty() && number(c.arg(2)).is_none() {
                    self.warnings
                        .push(c.warning("invalid initial switch setting"));
                    return Ok(());
                }
                if initial < 0 {
                    self.warnings
                        .push(c.warning("negative initial switch setting"));
                    initial = a;
                }
                let spring = if fixed || c.arg(3).is_empty() {
                    None
                } else {
                    Some(c.arg(3).to_ascii_lowercase().parse().unwrap_or_else(|_| {
                        self.warnings
                            .push(c.warning("invalid switch spring return"));
                        false
                    }))
                };
                Event::Switch {
                    rail: RailId(a),
                    other: RailId(d),
                    initial: RailId(initial),
                    fixed,
                    trailing: k == "switcht",
                    spring,
                    name: c.arg(if fixed { 2 } else { 4 }).into(),
                    tracks: [c.arg(5).into(), c.arg(6).into()],
                }
            }
            "patternobj" => Event::Pattern {
                id: a,
                rail: RailId(d),
                interval: c.num(2, 0.),
                span: c.num(3, 0.),
                offset: DVec2::new(c.num(4, 0.), c.num(5, 0.)),
                models: (6..c.args.len()).map(|i| c.int(i, 0)).collect(),
            },
            "patternend" => Event::PatternEnd(a),
            _ => {
                self.warnings.push(c.warning("unsupported track command"));
                return Ok(());
            }
        };
        self.events.push(PlacedEvent::new(p, event));
        Ok(())
    }
}
pub(super) fn rain(intensity: i32) -> Event {
    beacon(21, intensity, -1)
}
