//! TrainXmlParser.cs:62-102 and Formats.OpenBve/XML/XMLFile.cs:54-96.
//! Train.dat and extensions.cfg supply the consist. Read its optional
//! coupler settings and driver's supervision device in declaration order.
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
                if count - 1 != driver.0 {
                    continue;
                }
            } else if !key.eq_ignore_ascii_case("Coupler") {
                continue;
            }
            let line = doc.text_pos_at(block.range().start).row as usize;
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
                linked = read_text(&file, None)?;
                fragment = xml(&file, &linked.text)?;
                let Some(node) = child(fragment.root_element(), key) else {
                    self.warnings
                        .push(warning(path, line, format!("missing {key} in {name}")));
                    continue;
                };
                node
            } else {
                continue;
            };
            if car {
                device = SupervisionConfig::parse(node);
                continue;
            }
            let Some(index) = count.checked_sub(1).filter(|_| count < self.cars.len()) else {
                self.warnings
                    .push(warning(path, line, "unexpected extra coupler"));
                continue;
            };
            let value = |name| {
                child(node, name)
                    .and_then(|v| v.text())
                    .unwrap_or_default()
                    .trim()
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
