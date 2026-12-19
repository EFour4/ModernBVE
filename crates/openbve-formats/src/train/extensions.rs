use super::{CarSpec, TrainDat, strip_comment, warning};
use crate::{
    DiagnosticWarning, FormatError,
    encoding::{TextEncoding, read_text},
    numeric::number,
    vfs::combine_file,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Consist {
    pub plugin: Option<PathBuf>,
    pub driver_view: DriverView,
    pub cars: Vec<Car>,
    pub warnings: Vec<DiagnosticWarning>,
}

/// Driver-only overrides from train.xml. Reversing the consist keeps the
/// selected driver's cab facing forward.
#[derive(Clone, Debug, Default)]
pub struct DriverView {
    pub animated: Option<PathBuf>,
    /// Metres relative to the centre of the driver car.
    pub position: Option<[f64; 3]>,
    /// Authored yaw, pitch, roll in radians (OpenBVE signs).
    pub direction: [f64; 3],
    /// Optional authored bounds per axis (negative, positive).
    pub limits: [[Option<f64>; 2]; 3],
    pub shoulder_height: Option<f64>,
    pub head_height: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Car {
    pub interior: Option<DriverView>,
    pub motor: bool,
    pub mass: f64,
    pub length: f64,
    pub beacon_receiver: f64,
    pub visible_from_interior: bool,
    pub loading_sway: bool,
    pub body: Exterior,
    pub front_bogie: Exterior,
    pub rear_bogie: Exterior,
    pub coupler: Coupler,
}

#[derive(Clone, Debug)]
pub struct Exterior {
    /// BVE asset reference, resolved by read_extensions_cfg.
    pub object: Option<PathBuf>,
    pub reversed: bool,
    /// Effective [rear, front] positions assuming any referenced object loads.
    pub axles: [f64; 2],
}
impl Consist {
    /// Loading.cs calls TrainBase.Reverse(false). Keep the cab interior facing forward.
    pub fn reverse(&mut self, dat: &mut TrainDat) {
        if self.cars.is_empty() {
            return;
        }
        self.cars.reverse();
        // The player uses a single forward-facing cab model. Attach it to
        // the corresponding leading position in the new formation.
        dat.cab.car.0 = dat.cab.car.0.min(self.cars.len() - 1);
        for car in &mut self.cars {
            std::mem::swap(&mut car.front_bogie, &mut car.rear_bogie);
            for model in [&mut car.body, &mut car.front_bogie, &mut car.rear_bogie] {
                model.reversed = !model.reversed;
                model.axles = [-model.axles[1], -model.axles[0]];
            }
        }
        // Connections belong to gaps. Move the trailing dummy back to the tail.
        for i in 1..self.cars.len() {
            let (left, right) = self.cars.split_at_mut(i);
            std::mem::swap(&mut left[i - 1].coupler, &mut right[0].coupler);
        }
    }
}
impl Exterior {
    fn new(radius: f64) -> Self {
        Self {
            object: None,
            reversed: false,
            axles: [-radius, radius],
        }
    }
    pub(super) fn apply_reversal(&mut self) {
        if self.reversed && self.object.is_some() {
            self.axles = [-self.axles[1], -self.axles[0]];
        }
    }
}

#[derive(Clone, Debug)]
pub struct Coupler {
    pub object: Option<PathBuf>,
    pub distances: [f64; 2],
    pub can_uncouple: bool,
    pub behaviour: UncouplingBehaviour,
}

/// TrainManager/Brake/UncouplingBehaviour.cs, in XML enum order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UncouplingBehaviour {
    Emergency,
    EmergencyPlayer,
    EmergencyUncoupledConsist,
    ReleasedUncoupledConsist,
    Released,
}

impl CarSpec {
    pub(super) fn count(&self) -> Result<usize, FormatError> {
        // Bound allocations even if the caller has modified a parsed CarSpec.
        let n = self.motors.saturating_add(self.trailers);
        if self.motors == 0 || n > 65536 {
            return Err(FormatError::Invalid(format!(
                "Invalid or oversized consist of {n} cars"
            )));
        }
        Ok(n)
    }

    /// TrainDatParser.cs, assign motor cars (including its fractional-spacing carry).
    fn motor_positions(&self) -> Result<Vec<bool>, FormatError> {
        let n = self.count()?;
        let mut motor = vec![false; n];
        let front = self.front_motor || self.trailers == 0;
        match self.motors {
            1 => motor[if front { 0 } else { n - 1 }] = true,
            2 => {
                let (i, j) = if front {
                    (0, n - 1)
                } else if self.trailers == 1 {
                    (1, 2)
                } else {
                    ((n - 1).div_ceil(4), 3 * (n - 1) / 4)
                };
                motor[i] = true;
                motor[j] = true;
            }
            _ => {
                let first = usize::from(!self.front_motor);
                motor[first] = true;
                let step = 1. + (self.trailers as f64 - first as f64) / (self.motors - 1) as f64;
                let mut x = first as f64;
                let mut carry = 0.;
                loop {
                    let y = x + step - carry;
                    x = y.ceil();
                    carry = x - y;
                    let Some(m) = motor.get_mut(x as usize) else {
                        break;
                    };
                    *m = true;
                }
            }
        }
        Ok(motor)
    }
}

impl TrainDat {
    /// Instantiate train.dat defaults for trains without an extensions.cfg.
    pub fn consist(&self) -> Result<Consist, FormatError> {
        let c = &self.car;
        let cars = c
            .motor_positions()?
            .into_iter()
            .map(|motor| Car {
                interior: None,
                motor,
                mass: if motor { c.motor_mass } else { c.trailer_mass },
                length: c.length,
                beacon_receiver: 0.5 * c.length,
                visible_from_interior: false,
                // CarBase.cs initializes this true, but any [CarN] block
                // unconditionally assigns the boolean (false when missing).
                loading_sway: true,
                body: Exterior::new(0.4 * c.length),
                rear_bogie: Exterior::new(1.),
                front_bogie: Exterior::new(1.),
                coupler: Coupler {
                    object: None,
                    distances: [0.9 * 0.3, 1.1 * 0.3],
                    // Coupler.cs defaults, before optional XML overrides.
                    can_uncouple: true,
                    behaviour: UncouplingBehaviour::EmergencyUncoupledConsist,
                },
            })
            .collect();
        Ok(Consist {
            plugin: None,
            driver_view: DriverView::default(),
            cars,
            warnings: vec![],
        })
    }
}

/// Resolve object files relative to the supplied configuration, skipping missing
/// objects with a warning before applying reversal to their axle positions.
pub fn read_extensions_cfg(
    path: &Path,
    encoding: Option<TextEncoding>,
    train: &TrainDat,
) -> Result<Consist, FormatError> {
    let base = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    parse(path, &read_text(path, encoding)?.text, train, Some(base))
}

/// Parse an in-memory config without filesystem access. Object paths remain relative.
pub fn parse_extensions_cfg(text: &str, train: &TrainDat) -> Result<Consist, FormatError> {
    parse(Path::new("extensions.cfg"), text, train, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Section {
    Exterior,
    Body(usize),
    Bogie(usize),
    Coupler(usize),
}

impl Section {
    fn parse(name: &str, count: usize) -> Option<Self> {
        let s = name
            .trim_matches(['[', ']'])
            .replace(' ', "")
            .to_ascii_lowercase();
        if s == "exterior" {
            return Some(Self::Exterior);
        }
        let key = s.trim_end_matches(|c: char| c.is_ascii_digit());
        let index = s[key.len()..].parse::<usize>().ok()?;
        match key {
            "car" if index < count => Some(Self::Body(index)),
            "coupler" if index < count => Some(Self::Coupler(index)),
            "bogie" if index < 2 * count => Some(Self::Bogie(index)),
            _ => None,
        }
    }

    fn bogie(cars: &mut [Car], idx: usize) -> &mut Exterior {
        let car = &mut cars[idx / 2];
        if idx.is_multiple_of(2) {
            &mut car.rear_bogie
        } else {
            &mut car.front_bogie
        }
    }

    fn begin(self, cars: &mut [Car]) {
        match self {
            Self::Body(i) => {
                cars[i].visible_from_interior = false;
                cars[i].loading_sway = false;
                cars[i].body.reversed = false;
            }
            Self::Bogie(i) => Self::bogie(cars, i).reversed = false,
            _ => {}
        }
    }

    fn finish(self, cars: &mut [Car], keys: &HashSet<String>) {
        if !keys.contains("axles") {
            match self {
                Self::Body(i) if !keys.contains("length") => {
                    let r = 0.4 * cars[i].length;
                    cars[i].body.axles = [-r, r];
                }
                // Bogie.Length is zero-initialized in TrainManager/Car/Bogie/Bogie.cs.
                Self::Bogie(i) => Self::bogie(cars, i).axles = [-0., 0.],
                _ => {}
            }
        }
    }

    fn assign(self, cars: &mut [Car], key: &str, value: &str, base: Option<&Path>) -> bool {
        let flag = value == "1" || value.eq_ignore_ascii_case("true");
        if value.is_empty() {
            return false;
        }
        if self == Self::Exterior || key == "object" {
            let target = match self {
                Self::Exterior => {
                    let Some(car) = key.parse::<usize>().ok().and_then(|i| cars.get_mut(i)) else {
                        return false;
                    };
                    &mut car.body.object
                }
                Self::Body(i) => &mut cars[i].body.object,
                Self::Bogie(i) => &mut Self::bogie(cars, i).object,
                Self::Coupler(i) => &mut cars[i].coupler.object,
            };
            let Some(path) = object_path(base, value, self == Self::Exterior) else {
                return false;
            };
            *target = Some(path);
            return true;
        }
        match (self, key) {
            (Self::Body(i), "length") => {
                let Some(length) = number(value).filter(|x| *x > 0.) else {
                    return false;
                };
                cars[i].length = length;
                cars[i].beacon_receiver = 0.5 * length;
            }
            (Self::Body(i), "visiblefrominterior") => cars[i].visible_from_interior = flag,
            (Self::Body(i), "loadingsway") => cars[i].loading_sway = flag,
            (Self::Coupler(i), "distances") => {
                return assign_pair(value, &mut cars[i].coupler.distances, true);
            }
            (Self::Body(_) | Self::Bogie(_), _) => {
                let model = match self {
                    Self::Body(i) => &mut cars[i].body,
                    Self::Bogie(i) => Self::bogie(cars, i),
                    _ => return false,
                };
                match key {
                    "reversed" => model.reversed = flag,
                    "axles" => {
                        return assign_pair(value, &mut model.axles, false);
                    }
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }
}

// Block.GetVector2 diagnoses bad components but still supplies zero to
// the section parser. Equal distances are legal only for couplers.
fn assign_pair(s: &str, target: &mut [f64; 2], equal_allowed: bool) -> bool {
    let mut fields = s.split(',');
    let a = fields.next().and_then(number);
    let b = fields.next().and_then(number);
    let values = [a.unwrap_or_default(), b.unwrap_or_default()];
    if values[0] > values[1] || (!equal_allowed && values[0] == values[1]) {
        return false;
    }
    *target = values;
    a.is_some() && b.is_some()
}

fn object_path(base: Option<&Path>, value: &str, indexed: bool) -> Option<PathBuf> {
    let Some(base) = base else {
        return Some(value.into());
    };
    let file = combine_file(base, value).ok()?.0;
    if file.is_file() {
        return Some(file);
    }
    // ConfigFile.GetPath retries extensionless keys as BMP; GetIndexedPath does not.
    if !indexed && Path::new(value).extension().is_none() {
        let fallback = combine_file(base, &format!("{value}.bmp")).ok()?.0;
        return fallback.is_file().then_some(fallback);
    }
    None
}

fn parse(
    path: &Path,
    text: &str,
    train: &TrainDat,
    base: Option<&Path>,
) -> Result<Consist, FormatError> {
    let mut result = train.consist()?;
    let cars = &mut result.cars;
    let warnings = &mut result.warnings;
    let mut section: Option<Section> = None;
    let mut seen = HashSet::new();
    let mut keys = HashSet::new();
    for (i, line) in text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(strip_comment)
        .enumerate()
    {
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(s) = section {
                s.finish(cars, &keys);
            }
            keys.clear();
            section = Section::parse(line, cars.len());
            if let Some(s) = section {
                if !seen.insert(s) && matches!(s, Section::Body(_) | Section::Bogie(_)) {
                    warnings.push(warning(path, i + 1, format!("Duplicate section {line}")));
                }
                s.begin(cars);
            } else {
                warnings.push(warning(
                    path,
                    i + 1,
                    format!("Unknown or out-of-range section {line}"),
                ));
            }
            continue;
        }
        if let (Some(s), Some((k, v))) = (section, line.split_once('=')) {
            let key = k.replace(' ', "").to_ascii_lowercase();
            if !keys.insert(key.clone()) {
                warnings.push(warning(path, i + 1, format!("Duplicate key {line}")));
                if s != Section::Exterior {
                    continue;
                }
            }
            if s.assign(cars, &key, v.trim(), base) {
                continue;
            }
        }
        warnings.push(warning(
            path,
            i + 1,
            format!("Invalid or unused extensions.cfg directive: {line}"),
        ));
    }
    if let Some(s) = section {
        s.finish(cars, &keys);
    }
    let mut bodies = 0;
    let mut bogies = 0;
    for car in &mut *cars {
        car.body.apply_reversal();
        bodies += usize::from(car.body.object.is_some());
        for bogie in [&mut car.front_bogie, &mut car.rear_bogie] {
            bogie.apply_reversal();
            bogies += usize::from(bogie.object.is_some());
        }
    }
    if bodies > 0 && bodies < cars.len() {
        warnings.push(warning(path, 1, "Incomplete set of exterior objects"));
    }
    if bogies > 0 && bogies < 2 * cars.len() {
        warnings.push(warning(path, 1, "Incomplete set of bogie objects"));
    }
    Ok(result)
}
