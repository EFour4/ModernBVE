//! LokSim3D objects, groups and batch animation controllers.
//!
//! Sources in the read-only snapshot:
//! - `reference/OpenBVE-master/source/Plugins/Object.LokSim/Plugin.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.LokSim/Functions.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.LokSim/ObjectParser.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.LokSim/GroupParser.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/System/Path.Loksim3D.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector3.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Objects/Helpers/MeshBuilder.cs`
//!
//! Both ShowOn and HideOn call GetAnimatedFunction with Hidden=false.
//! That function also interchanges the logical 'or' and 'and' tokens.
//! Group rotations accumulate in degrees, in the order Y, Z, X.
//! Positions stay in native left-handed axes. The reference negates Z only
//! for the OpenGL state matrix. The caller supplies extra package search roots.

use super::{Builder, Result};
use crate::{
    BatchAction, BatchController, DiagnosticWarning, FormatError, FunctionScriptProgram, Material,
    MeshVertex, StaticMesh32,
    encoding::{TextEncoding, decode_text},
    texture::load_texture,
    vfs::combine_literal_file,
};
use glam::{DVec2, DVec3};
use openbve_math::{Radians64, rotate};
use roxmltree::{Document, Node};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn read_loksim(path: &Path) -> Result<StaticMesh32> {
    read_with_options(path, None, &[])
}

/// Extra search roots are tried in order after the XML file's own directory.
/// They can include the simulator package folder and user/public asset folders.
pub fn read_with_options(
    path: &Path,
    encoding: Option<TextEncoding>,
    roots: &[PathBuf],
) -> Result<StaticMesh32> {
    let mut reader = Reader {
        roots,
        encoding,
        ancestors: Vec::new(),
        mesh: StaticMesh32::default(),
    };
    reader.visit(path, Placement::default())?;
    Ok(reader.mesh)
}

#[derive(Default)]
struct Placement {
    parent: DVec3,
    offset: DVec3,
    angles: DVec3,
    visible: Option<FunctionScriptProgram>,
}

struct Reader<'a> {
    roots: &'a [PathBuf],
    encoding: Option<TextEncoding>,
    ancestors: Vec<PathBuf>,
    mesh: StaticMesh32,
}

fn xml_text(path: &Path, explicit: Option<TextEncoding>) -> Result<String> {
    let bytes = fs::read(path).map_err(|e| FormatError::io(path, e))?;
    // Read the ASCII-compatible declaration before decoding non-UTF-8 filenames.
    let mut encoding = explicit;
    if encoding.is_none()
        && bytes.starts_with(b"<?xml")
        && let Some(end) = bytes.iter().position(|b| *b == b'>')
        && let Ok(header) = std::str::from_utf8(&bytes[..end])
        && let Some((_, suffix)) = header.split_once("encoding")
        && let Some(label) = suffix.split(['\'', '"']).nth(1)
    {
        encoding = Some(match label.to_ascii_lowercase().as_str() {
            "iso-8859-1" | "latin1" => TextEncoding::Windows1252,
            _ => TextEncoding::from_label(label).ok_or_else(|| {
                FormatError::Unsupported(format!("{}: XML encoding {label}", path.display()))
            })?,
        });
    }
    let text = decode_text(&bytes, path, encoding)?.text;
    if !text.contains("\"\"") {
        return Ok(text);
    }
    // Functions.SanitizeXml consumes the third character with the paired
    // quotes, keeping a single quote only for the triple-quote terminator.
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut previous = None;
    while let Some(c) = chars.next() {
        if c == '"' && previous != Some('=') && chars.peek() == Some(&'"') {
            chars.next();
            previous = chars.next();
            if previous == Some('"') {
                result.push('"');
            }
        } else {
            result.push(c);
            previous = Some(c);
        }
    }
    Ok(result)
}

fn location(node: Node<'_, '_>) -> (usize, usize) {
    let at = node.document().text_pos_at(node.range().start);
    (at.row as usize, at.col as usize)
}

fn problem(path: &Path, node: Node<'_, '_>, reason: impl Into<String>) -> FormatError {
    let (line, column) = location(node);
    FormatError::parse(path, line, column, reason)
}

fn visibility(input: &str) -> Result<FunctionScriptProgram> {
    let mut expression = String::new();
    for (i, token) in input.split_whitespace().enumerate() {
        let token = token.to_lowercase();
        let unknown = || FormatError::Unsupported(format!("LokSim visibility token {token}"));
        let part = if i % 2 == 1 {
            match token.as_str() {
                "or" => " & ",
                "and" => " | ",
                _ => return Err(unknown()),
            }
        } else if token.starts_with("spitzenlicht1-an") || token.starts_with("schlusslicht2-an") {
            "reversernotch == -1"
        } else if token.starts_with("schlusslicht1-an") || token.starts_with("spitzenlicht2-an") {
            "reversernotch == 1"
        } else if token.starts_with("tür") && token.ends_with("offen") {
            let number = token
                .chars()
                .nth(3)
                .and_then(|n| n.to_digit(10))
                .ok_or_else(unknown)?;
            if number % 2 == 0 {
                "rightdoors != 0"
            } else {
                "leftdoors != 0"
            }
        } else if token.starts_with("rauch") {
            let mut words = token.split('_').skip(1);
            match (words.next(), words.next()) {
                (Some("stand"), _) => "reversernotch == 0 | powernotch == 0",
                (Some("fahrt"), Some("vor")) => "reversernotch == 1 & powernotch > 0",
                (Some("fahrt"), Some("rueck")) => "reversernotch == -1 & powernotch > 0",
                _ => return Err(unknown()),
            }
        } else {
            return Err(unknown());
        };
        expression.push_str(part);
    }
    // Native single-state visibility ends in "1 == --" (visible 0, hidden -1).
    FunctionScriptProgram::infix(&format!("(({expression}) == 1) - 1"))
}

impl Reader<'_> {
    fn warn(&mut self, path: &Path, node: Node<'_, '_>, message: impl Into<String>) {
        let (line, column) = location(node);
        self.mesh.warnings.push(DiagnosticWarning {
            path: path.to_owned(),
            line,
            column,
            message: message.into(),
        });
    }

    fn vector(&mut self, path: &Path, node: Node<'_, '_>, key: &str) -> DVec3 {
        let Some(value) = node.attribute(key) else {
            return DVec3::ZERO;
        };
        let mut result = DVec3::ZERO;
        let mut valid = true;
        let mut count = 0;
        for (i, item) in value.split(';').enumerate() {
            count += 1;
            if i < 3 {
                if let Ok(v) = item.trim().parse::<f64>()
                    && v.is_finite()
                {
                    result[i] = v;
                } else {
                    valid = false;
                }
            }
        }
        if count != 3 || !valid {
            self.warn(path, node, format!("invalid {key} vector {value}"));
        }
        result
    }

    fn resource(&mut self, path: &Path, node: Node<'_, '_>, name: &str) -> Result<Option<PathBuf>> {
        let base = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = name.trim();
        for directory in std::iter::once(base).chain(self.roots.iter().map(PathBuf::as_path)) {
            let resolved = combine_literal_file(directory, name)?.0;
            if resolved.is_file() {
                return Ok(Some(resolved));
            }
        }
        if name.starts_with(['/', '\\']) {
            let top = name.split(['/', '\\']).find(|s| !s.is_empty());
            for ancestor in base.ancestors() {
                if let Some(top) = top
                    && ancestor
                        .file_name()
                        .is_some_and(|s| s.eq_ignore_ascii_case(top))
                    && let Some(parent) = ancestor.parent()
                    && !parent.as_os_str().is_empty()
                {
                    let file = combine_literal_file(parent, name)?.0;
                    if file.is_file() {
                        return Ok(Some(file));
                    }
                }
            }
        }
        self.warn(path, node, format!("LokSim resource not found: {name}"));
        Ok(None)
    }

    fn visit(&mut self, path: &Path, pose: Placement) -> Result<()> {
        let canonical = path.canonicalize().map_err(|e| FormatError::io(path, e))?;
        if self.ancestors.len() >= 128 || self.ancestors.contains(&canonical) {
            return Err(FormatError::Invalid(format!(
                "cyclic or excessively nested LokSim group: {}",
                path.display()
            )));
        }
        self.ancestors.push(canonical);
        let text = xml_text(path, self.encoding)?;
        let fallback;
        let doc = match Document::parse(&text) {
            Ok(doc) => doc,
            Err(error) => {
                if !text.contains("GRUPPENOBJECT") {
                    return Err(FormatError::parse(
                        path,
                        error.pos().row as usize,
                        error.pos().col as usize,
                        error.to_string(),
                    ));
                }
                fallback = collapse_group(&text);
                Document::parse(&fallback).map_err(|_| {
                    FormatError::parse(
                        path,
                        error.pos().row as usize,
                        error.pos().col as usize,
                        error.to_string(),
                    )
                })?
            }
        };
        let root = doc.root_element();
        match root.tag_name().name() {
            "GRUPPENOBJECT" => self.group(path, root, pose)?,
            "OBJECT" => self.object(path, root, pose)?,
            tag => {
                return Err(problem(
                    path,
                    root,
                    format!("unsupported LokSim root {tag}"),
                ));
            }
        }
        self.ancestors.pop();
        Ok(())
    }

    fn group(&mut self, path: &Path, root: Node<'_, '_>, pose: Placement) -> Result<()> {
        if pose.visible.is_some() {
            self.warn(
                path,
                root,
                "LokSim does not apply group-level visibility to child groups",
            );
        }
        for obj in root.children().filter(Node::is_element) {
            if obj.has_tag_name("Props") {
                continue;
            }
            if !obj.has_tag_name("Object") {
                self.warn(path, obj, "unknown LokSim group element");
                continue;
            }
            for props in obj.children().filter(|n| n.has_tag_name("Props")) {
                let Some(name) = props.attribute("Name").filter(|s| !s.trim().is_empty()) else {
                    self.warn(path, props, "missing group member name");
                    continue;
                };
                let Some(child) = self.resource(path, props, name)? else {
                    continue;
                };
                let mut member = Placement {
                    parent: pose.parent + pose.offset,
                    offset: self.vector(path, props, "Position"),
                    angles: pose.angles + self.vector(path, props, "Rotation"),
                    visible: None,
                };
                for a in props.attributes() {
                    match a.name() {
                        "ShowOn" | "HideOn" => match visibility(a.value()) {
                            Ok(program) => member.visible = Some(program),
                            Err(e) => self.warn(path, props, e.to_string()),
                        },
                        "Name" | "Position" | "Rotation" => {}
                        key => self.warn(path, props, format!("unknown group property {key}")),
                    }
                }
                self.visit(&child, member)?;
            }
        }
        Ok(())
    }

    fn object(&mut self, path: &Path, root: Node<'_, '_>, pose: Placement) -> Result<()> {
        let mut b = Builder::default();
        let mut surface = Surface::default();
        let mut properties = false;
        let mut points = Vec::new();
        for node in root.children().filter(Node::is_element) {
            if node.has_tag_name("Props") && !properties {
                properties = true;
                surface = self.surface(path, node)?;
                continue;
            }
            if !matches!(node.tag_name().name(), "Point" | "Flaeche") {
                self.warn(
                    path,
                    node,
                    format!("unexpected object element {}", node.tag_name().name()),
                );
                continue;
            }
            for props in node.children().filter(|n| n.has_tag_name("Props")) {
                if node.has_tag_name("Point") {
                    if props.attribute("Vekt").is_none() {
                        self.warn(path, props, "vertex without Vekt");
                        continue;
                    }
                    let position = self.vector(path, props, "Vekt");
                    let normal = self.vector(path, props, "Normal").normalize_or_zero();
                    points.push(MeshVertex {
                        position,
                        normal,
                        ..Default::default()
                    });
                    // ObjectParser retains one original vertex in addition to
                    // each face-specific copy with its own pixel UV.
                    b.vertices.push(MeshVertex {
                        position,
                        ..Default::default()
                    });
                } else {
                    face(path, props, &points, &mut b, &surface)?;
                }
            }
        }
        let axis_angles = [
            (DVec3::Y, pose.angles.x),
            (DVec3::Z, pose.angles.y),
            (DVec3::X, pose.angles.z),
        ];
        for (axis, degrees) in axis_angles {
            if degrees == 0. {
                continue;
            }
            let angle = Radians64(degrees.to_radians());
            for v in &mut b.vertices {
                v.position = rotate(v.position, axis, angle);
            }
            for corner in b.faces.iter_mut().flat_map(|f| &mut f.corners) {
                corner.normal = rotate(corner.normal, axis, angle);
            }
        }
        // GroupParser creates auto-rotating states before applying the
        // member's local translation. Ancestor translations still apply.
        let translation = if surface.billboard {
            pose.parent
        } else {
            pose.parent + pose.offset
        };
        let mut wrap = [false; 2];
        for v in &mut b.vertices {
            v.position += translation;
            wrap[0] |= !(0.0..=1.).contains(&v.uv.x);
            wrap[1] |= !(0.0..=1.).contains(&v.uv.y);
        }
        surface.material.wrap = Some(wrap);
        b.materials.push(surface.material);
        let first = self.mesh.batches.len();
        b.append(&mut self.mesh)?;
        let action = if surface.billboard {
            Some(BatchAction::Rotate {
                axis: DVec3::Y,
                program: FunctionScriptProgram::infix("billboardx")?,
            })
        } else {
            pose.visible.map(BatchAction::State)
        };
        if let Some(action) = action
            && first < self.mesh.batches.len()
        {
            self.mesh.controllers.push(BatchController {
                batches: first..self.mesh.batches.len(),
                action,
            });
        }
        Ok(())
    }

    fn surface(&mut self, path: &Path, node: Node<'_, '_>) -> Result<Surface> {
        let mut s = Surface::default();
        let mut explicit = false;
        let mut first = false;
        let mut first_pixel = [0; 3];
        for attr in node.attributes() {
            let value = attr.value();
            match attr.name() {
                "Texture" if !value.is_empty() => {
                    if let Some(file) = self.resource(path, node, value)? {
                        match load_texture(&file, None) {
                            Ok(image) => {
                                s.width = image.width;
                                s.height = image.height;
                                if let Some(pixel) = image.rgba.first_chunk::<3>() {
                                    first_pixel = *pixel;
                                }
                                s.material.daytime = Some(super::texture_name(&file)?);
                            }
                            Err(e) => self.warn(path, node, e.to_string()),
                        }
                    }
                }
                "TransTexture" if !value.is_empty() => {
                    s.material.transparency_texture = self
                        .resource(path, node, value)?
                        .as_deref()
                        .map(super::texture_name)
                        .transpose()?;
                }
                "Texture" | "TransTexture" => {}
                "Transparent" => {
                    if !explicit && value == "TRUE" {
                        s.material.transparent_color = Some([0; 3]);
                    }
                }
                "TransparentTyp" => {
                    explicit = true;
                    match value {
                        "0" | "3" | "4" => {
                            first = false;
                            s.material.transparent_color = None;
                        }
                        "1" => {
                            first = false;
                            s.material.transparent_color = Some([0; 3]);
                        }
                        "2" => first = true,
                        "5" => {}
                        _ => self.warn(path, node, format!("unknown transparency type {value}")),
                    }
                }
                "Drawrueckseiten" => s.double_sided = matches!(value, "TRUE" | ""),
                "AutoRotate" => s.billboard = value == "TRUE",
                key => s
                    .material
                    .properties
                    .push((key.to_owned(), value.to_owned())),
            }
        }
        if first {
            s.material.transparent_color = Some(first_pixel);
        }
        Ok(s)
    }
}

#[derive(Default)]
struct Surface {
    width: u32,
    height: u32,
    double_sided: bool,
    billboard: bool,
    material: Material,
}

fn face(
    path: &Path,
    node: Node<'_, '_>,
    points: &[MeshVertex],
    b: &mut Builder,
    s: &Surface,
) -> Result<()> {
    let indices = node
        .attribute("Points")
        .ok_or_else(|| problem(path, node, "face has no Points"))?;
    let mut uv = node.attribute("Texture").map(|value| value.split(';'));
    let start = b.vertices.len();
    for token in indices.split(';') {
        let mut vertex = token
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|i| points.get(i))
            .copied()
            .ok_or_else(|| problem(path, node, format!("invalid point index {token}")))?;
        if let Some(values) = &mut uv {
            let (x, y) = values
                .next()
                .and_then(|pair| pair.split_once(','))
                .ok_or_else(|| problem(path, node, "missing pixel UV pair"))?;
            let pixel = |v: &str| {
                v.trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .ok_or_else(|| problem(path, node, "invalid pixel UV"))
            };
            let (x, y) = (pixel(x)?, pixel(y)?);
            if s.width > 0 && s.height > 0 {
                vertex.uv = DVec2::new(
                    f64::from(x / s.width as f32),
                    f64::from(y / s.height as f32),
                );
            }
        }
        b.vertices.push(vertex);
    }
    b.push_face(start..b.vertices.len(), 0, s.double_sided, false)
}

fn collapse_group(text: &str) -> String {
    let mut out = String::new();
    let mut last = None;
    for c in text.lines().flat_map(str::chars) {
        if matches!(c, ' ' | '"') && last == Some(c) {
            continue;
        }
        out.push(c);
        last = Some(c);
    }
    out
}
