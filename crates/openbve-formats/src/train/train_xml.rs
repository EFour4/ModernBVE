//! TrainXmlParser.cs:62-102 and Formats.OpenBve/XML/XMLFile.cs:54-96.
//! Train.dat supplies the base consist. Read its optional
//! car models, driver's view, couplers and supervision in declaration order.
use super::{CarIndex, Consist, SupervisionConfig, UncouplingBehaviour, warning};
use crate::{FormatError, encoding::read_text, numeric::number, vfs::AssetVfs};
use roxmltree::{Document, Node};
use std::path::Path;

fn xml<'a>(path: &Path, text: &'a str) -> Result<Document<'a>, FormatError> {
    Document::parse(text).map_err(|error| {
        FormatError::parse(
            path,
            error.pos().row as usize,
            error.pos().col as usize,
            error.to_string(),
        )
    })
}

fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name))
}

fn vector(text: &str) -> Option<[f64; 3]> {
    let mut fields = text.split(',');
    let result = [
        number(fields.next()?)?,
        number(fields.next()?)?,
        number(fields.next()?)?,
    ];
    fields.next().is_none().then_some(result)
}

fn field<'a>(node: Node<'a, 'a>, key: &str) -> &'a str {
    child(node, key)
        .and_then(|n| n.text())
        .unwrap_or_default()
        .trim()
}

fn flag(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn exterior(model: &mut super::Exterior, node: Node<'_, '_>, object: Option<std::path::PathBuf>) {
    model.apply_reversal();
    model.object = object;
    model.reversed = flag(field(node, "Reversed")).unwrap_or_default();
    for (axis, key) in model.axles.iter_mut().zip(["RearAxle", "FrontAxle"]) {
        if let Some(n) = number(field(node, key)).filter(|n| n.is_finite()) {
            *axis = n;
        }
    }
    model.apply_reversal();
}

impl Consist {
    pub fn apply_train_xml(
        &mut self,
        path: &Path,
        driver: CarIndex,
    ) -> Result<Option<SupervisionConfig>, FormatError> {
        let source = read_text(path, None)?;
        let doc = xml(path, &source.text)?;
        let train = child(doc.root_element(), "Train")
            .ok_or_else(|| FormatError::parse(path, 1, 1, "missing Train element"))?;
        let vfs = AssetVfs::new(path.parent().unwrap_or(Path::new(".")))?;
        let plugin = field(train, "Plugin");
        if !plugin.is_empty() {
            let file = vfs.file(Path::new("."), plugin)?.0;
            if file.is_file() {
                self.plugin = Some(file);
            } else {
                self.warnings
                    .push(warning(path, 1, format!("missing train plugin {plugin}")));
            }
        }
        if let Some(body) = child(train, "DriverBody") {
            self.driver_view.shoulder_height =
                number(field(body, "ShoulderHeight")).filter(|v| v.is_finite());
            self.driver_view.head_height =
                number(field(body, "HeadHeight")).filter(|v| v.is_finite());
        }
        let mut device = None;
        let mut count = 0usize;
        for block in train.children().filter(Node::is_element) {
            let key = block.tag_name().name();
            let car = key.eq_ignore_ascii_case("Car");
            if car {
                count += 1;
            } else if !key.eq_ignore_ascii_case("Coupler") {
                continue;
            }
            let line = doc.text_pos_at(block.range().start).row as usize;
            let mut declaration = path.to_path_buf();
            let linked;
            let fragment;
            let node = if block.children().any(|n| n.is_element()) {
                block
            } else if let Some(name) = block.text().map(str::trim).filter(|s| !s.is_empty()) {
                let file = vfs.file(Path::new("."), name)?.0;
                if file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
                {
                    self.warnings
                        .push(warning(path, line, "invalid XML block reference"));
                    continue;
                }
                if !file.is_file() {
                    self.warnings
                        .push(warning(path, line, format!("missing {key} file: {name}")));
                    continue;
                }
                declaration = file;
                linked = read_text(&declaration, None)?;
                fragment = xml(&declaration, &linked.text)?;
                let Some(node) = child(fragment.root_element(), key) else {
                    self.warnings
                        .push(warning(path, line, format!("missing {key} in {name}")));
                    continue;
                };
                node
            } else {
                continue;
            };
            let value = |name| field(node, name);
            let mut asset = |source: Node<'_, '_>, key| {
                let name = field(source, key);
                if name.is_empty() {
                    return None;
                }
                let base = declaration.parent().unwrap_or(Path::new("."));
                match vfs.file(base, name) {
                    Ok(file) if file.0.is_file() => Some(file.0),
                    _ => {
                        self.warnings.push(warning(
                            path,
                            line,
                            format!(
                                "car {count} {key}: unavailable asset {name} in {}",
                                declaration.display()
                            ),
                        ));
                        None
                    }
                }
            };
            if car {
                let Some(model) = self.cars.get_mut(count - 1) else {
                    self.warnings
                        .push(warning(path, line, "unexpected extra car"));
                    continue;
                };
                if let Some(length) = number(value("Length")).filter(|n| *n > 0.) {
                    model.length = length;
                    model.beacon_receiver = 0.5 * length;
                }
                if let Some(mass) = number(value("Mass")).filter(|v| v.is_finite() && *v > 0.) {
                    model.mass = mass;
                }
                model.motor = child(node, "DieselEngine").is_some()
                    || child(node, "ElectricEngine").is_some()
                    || flag(value("MotorCar")).unwrap_or_default();
                model.visible_from_interior =
                    flag(value("VisibleFromInterior")).unwrap_or(model.visible_from_interior);
                model.loading_sway = flag(value("LoadingSway")).unwrap_or(model.loading_sway);
                exterior(&mut model.body, node, asset(node, "Object"));
                for (name, model) in [
                    ("FrontBogie", &mut model.front_bogie),
                    ("RearBogie", &mut model.rear_bogie),
                ] {
                    if let Some(bogie) = child(node, name) {
                        exterior(model, bogie, asset(bogie, "Object"));
                    }
                }
                let mut view = super::DriverView {
                    shoulder_height: self.driver_view.shoulder_height,
                    head_height: self.driver_view.head_height,
                    ..Default::default()
                };
                if let Some(bounds) = child(node, "CameraRestriction") {
                    view.limits = [["Left", "Right"], ["Down", "Up"], ["Backwards", "Forwards"]]
                        .map(|axis| {
                            axis.map(|key| number(field(bounds, key)).filter(|v| v.is_finite()))
                        });
                }

                view.position =
                    vector(value("DriverPosition")).map(|[x, y, z]| [x, y, z + model.length * 0.5]);
                if let Some(file) = asset(node, "InteriorView") {
                    if file.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("animated") || ext.eq_ignore_ascii_case("xml")
                    }) {
                        view.animated = Some(file);
                        view.direction = vector(value("InteriorDirection"))
                            .unwrap_or_default()
                            .map(f64::to_radians);
                    } else {
                        self.warnings.push(warning(
                            path,
                            line,
                            format!(
                                "unsupported InteriorView {}, using default panel",
                                file.display()
                            ),
                        ));
                    }
                }

                if count - 1 == driver.0 {
                    device = SupervisionConfig::parse(node);
                    self.driver_view = view;
                } else if view.animated.is_some() {
                    model.interior = Some(view);
                }
                continue;
            }
            let Some(index) = count.checked_sub(1).filter(|_| count < self.cars.len()) else {
                self.warnings
                    .push(warning(path, line, "unexpected extra coupler"));
                continue;
            };
            let coupler = &mut self.cars[index].coupler;
            coupler.object = asset(node, "Object");
            let min = number(value("Minimum")).unwrap_or(0.);
            let max = number(value("Maximum")).unwrap_or(0.);
            if max < min {
                self.warnings
                    .push(warning(path, line, "coupler maximum below minimum"));
            }
            coupler.distances = [min, max.max(min)];
            coupler.can_uncouple = matches!(
                value("CanUncouple").to_ascii_lowercase().as_str(),
                "true" | "1"
            );
            coupler.behaviour = match value("UncouplingBehaviour").to_ascii_lowercase().as_str() {
                "emergencyplayer" | "1" => UncouplingBehaviour::EmergencyPlayer,
                "emergencyuncoupledconsist" | "2" => UncouplingBehaviour::EmergencyUncoupledConsist,
                "releaseduncoupledconsist" | "3" => UncouplingBehaviour::ReleasedUncoupledConsist,
                "released" | "4" => UncouplingBehaviour::Released,
                "" | "emergency" | "0" => UncouplingBehaviour::Emergency,
                _ => {
                    self.warnings
                        .push(warning(path, line, "unknown UncouplingBehaviour"));
                    UncouplingBehaviour::Emergency
                }
            };
        }
        Ok(device)
    }
}
