//! TrainXmlParser.cs:62-102 and Formats.OpenBve/XML/XMLFile.cs:54-96.
//! Train.dat and extensions.cfg supply the consist. Read its optional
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
            let value = |name| {
                child(node, name)
                    .and_then(|v| v.text())
                    .unwrap_or_default()
                    .trim()
            };
            if car {
                let Some(model) = self.cars.get_mut(count - 1) else {
                    self.warnings
                        .push(warning(path, line, "unexpected extra car"));
                    continue;
                };
                // TrainXmlParser.CarNode.cs uses the containing XML directory,
                // including for a <Car> that is itself a file reference.
                let mut asset = |key| {
                    let name = value(key);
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
                if let Some(length) = number(value("Length")).filter(|n| *n > 0.) {
                    model.length = length;
                    model.beacon_receiver = 0.5 * length;
                }
                if let Some(object) = asset("Object") {
                    // Undo any reversal inherited from extensions.cfg before
                    // applying the replacement's own axle order and reversal.
                    model.body.apply_reversal();
                    model.body.object = Some(object);
                    model.body.reversed = matches!(
                        value("Reversed").to_ascii_lowercase().as_str(),
                        "true" | "1"
                    );
                    if let (Some(rear), Some(front)) =
                        (number(value("RearAxle")), number(value("FrontAxle")))
                        && rear < front
                    {
                        model.body.axles = [rear, front];
                    }
                    model.body.apply_reversal();
                }
                if count - 1 == driver.0 {
                    device = SupervisionConfig::parse(node);
                    self.driver_view.position = vector(value("DriverPosition"))
                        .map(|[x, y, z]| [x, y, z + model.length * 0.5]);
                    if let Some(file) = asset("InteriorView") {
                        if file
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("animated"))
                        {
                            self.driver_view.animated = Some(file);
                            self.driver_view.direction = vector(value("InteriorDirection"))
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
                }
                continue;
            }
            let Some(index) = count.checked_sub(1).filter(|_| count < self.cars.len()) else {
                self.warnings
                    .push(warning(path, line, "unexpected extra coupler"));
                continue;
            };
            let coupler = &mut self.cars[index].coupler;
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
