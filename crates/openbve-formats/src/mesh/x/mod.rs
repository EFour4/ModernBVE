//! DirectX retained mode, 0302/0303 variants. Source paths:
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Plugin.cs`,
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Parsers/NewXParser.cs`,
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/Block.cs`,
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/Templates.cs`,
//! `reference/OpenBVE-master/source/Plugins/Object.DirectX/Helpers/VertexElement.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Math/Matrix4.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Math/Vectors/Vector3.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Graphics/Colors.Color24.cs` and
//! `reference/OpenBVE-master/source/OpenBveApi/Graphics/Colors.Color32.cs`.
//! Frame matrices transform coordinates only. Child matrices act before the
//! parent. The outer matrix is applied after finalization as in LoadTextualX.

mod tokens;

use super::{
    Builder, FormatError, Material, MeshVertex, Path, Result, StaticMesh32, TextEncoding, finalize,
};
use crate::{common::DiagnosticWarning, encoding::decode_text, vfs::combine_file};
use glam::{DMat4, DVec2, DVec3};
use std::{collections::HashMap, fs};
use tokens::Token;

fn invalid(message: impl Into<String>) -> FormatError {
    FormatError::Invalid(format!("XOF: {}", message.into()))
}

pub(super) fn read_x(
    path: &Path,
    explicit: Option<TextEncoding>,
    depth: usize,
) -> Result<StaticMesh32> {
    let data = fs::read(path).map_err(|e| FormatError::io(path, e))?;
    if !data.starts_with(b"xof ") && depth < 2 && data.is_ascii() {
        let name = decode_text(&data, path, explicit)?.text;
        if !name.trim().is_empty() && !name.trim().contains(['\r', '\n', '\0']) {
            let target = combine_file(super::parent(path), name.trim())?;
            return read_x(target.as_ref(), explicit, depth + 1);
        }
    }
    super::resolve_materials(parse_x_with_encoding(&data, path, explicit)?, path)
}

pub fn parse_x(data: &[u8], path: &Path) -> Result<StaticMesh32> {
    parse_x_with_encoding(data, path, None)
}

pub fn parse_x_with_encoding(
    data: &[u8],
    path: &Path,
    explicit: Option<TextEncoding>,
) -> Result<StaticMesh32> {
    let (header, body) = data
        .split_at_checked(16)
        .ok_or_else(|| invalid("missing header"))?;
    if !matches!(&header[..8], b"xof 0302" | b"xof 0303") {
        return Err(invalid("unknown version"));
    }
    let wide = match &header[12..] {
        b"0032" => false,
        b"0064" => true,
        _ => return Err(invalid("unknown float width")),
    };
    let flavor = &header[8..12];
    let expanded;
    let payload = if matches!(flavor, b"tzip" | b"bzip") {
        expanded = tokens::inflate(body)?;
        &expanded[..]
    } else {
        body
    };
    let binary = matches!(flavor, b"bin " | b"bzip");
    let tokens = if binary {
        tokens::binary(payload, wide, path, explicit)?
    } else if matches!(flavor, b"txt " | b"tzip") {
        tokens::textual(&decode_text(payload, path, explicit)?.text)?
    } else {
        return Err(invalid("unknown file encoding"));
    };
    let mut scene = Scene {
        path,
        binary,
        materials: HashMap::new(),
        mesh: StaticMesh32::default(),
        mesh_count: 0,
    };
    scene.visit(Cursor(&tokens), DMat4::IDENTITY, DMat4::IDENTITY, 0)?;
    if scene.mesh_count == 0 {
        return Err(invalid("missing Mesh template"));
    }
    finalize(Vec::new(), scene.mesh)
}

#[derive(Clone, Copy)]
struct Cursor<'a>(&'a [Token]);
struct Block<'a> {
    kind: &'a str,
    label: &'a str,
    data: Cursor<'a>,
}

impl<'a> Cursor<'a> {
    fn next(&mut self) -> Result<&'a Token> {
        let (token, rest) = self
            .0
            .split_first()
            .ok_or_else(|| invalid("unexpected end of block"))?;
        self.0 = rest;
        Ok(token)
    }
    fn name(&mut self) -> Result<&'a str> {
        match self.next()? {
            Token::Name(s) => Ok(s),
            _ => Err(invalid("expected name")),
        }
    }
    fn block(&mut self) -> Result<Block<'a>> {
        let mut label = "";
        let kind = if matches!(self.0.first(), Some(Token::Open)) {
            "reference"
        } else {
            let kind = self.name()?;
            if matches!(self.0.first(), Some(Token::Name(_))) {
                label = self.name()?;
            }
            kind
        };
        if !matches!(self.next()?, Token::Open) {
            return Err(invalid(format!("expected braces for {kind}")));
        }
        let mut level = 1;
        for (i, t) in self.0.iter().enumerate() {
            match t {
                Token::Open => level += 1,
                Token::Close => level -= 1,
                _ => {}
            }
            if level == 0 {
                let data = Cursor(&self.0[..i]);
                self.0 = &self.0[i + 1..];
                return Ok(Block { kind, label, data });
            }
        }
        Err(invalid(format!("unclosed {kind} block")))
    }
    fn value(&mut self) -> Result<f64> {
        match self.next()? {
            Token::Number(v) if v.is_finite() => Ok(*v),
            _ => Err(invalid("expected finite number")),
        }
    }
    fn int(&mut self) -> Result<usize> {
        let n = self.value()?;
        if n < 0. || n > f64::from(u32::MAX) || n.fract() != 0. {
            return Err(invalid("invalid unsigned integer"));
        }
        Ok(n as usize)
    }
    fn count(&mut self) -> Result<usize> {
        let n = self.int()?;
        if n > self.0.len() {
            return Err(invalid("count exceeds available tokens"));
        }
        Ok(n)
    }
    fn f32(&mut self) -> Result<f32> {
        let x = self.value()? as f32;
        if x.is_finite() {
            Ok(x)
        } else {
            Err(invalid("overflowing float"))
        }
    }
    fn scalar(&mut self) -> Result<f64> {
        Ok(f64::from(self.f32()?))
    }
    fn vec3(&mut self) -> Result<DVec3> {
        Ok(DVec3::new(self.scalar()?, self.scalar()?, self.scalar()?))
    }
    fn channel(&mut self) -> Result<u8> {
        Ok((255. * self.f32()?.clamp(0., 1.)) as u8)
    }
    fn rgb(&mut self) -> Result<[u8; 3]> {
        Ok([self.channel()?, self.channel()?, self.channel()?])
    }
    fn matrix(&mut self) -> Result<DMat4> {
        let mut values = [0.; 16];
        for v in &mut values {
            *v = self.scalar()?;
        }
        // Row-vector source transposed into glam column-vector convention.
        Ok(DMat4::from_cols_array(&values))
    }
}

struct Scene<'a> {
    path: &'a Path,
    binary: bool,
    materials: HashMap<String, Material>,
    mesh: StaticMesh32,
    mesh_count: usize,
}
impl Scene<'_> {
    fn warn(&mut self, message: String) {
        self.mesh.warnings.push(DiagnosticWarning {
            path: self.path.to_owned(),
            line: 1,
            column: 1,
            message,
        });
    }
    fn unknown(&mut self, kind: &str) {
        self.warn(format!("unhandled XOF template {kind}"));
    }

    fn visit(
        &mut self,
        mut input: Cursor<'_>,
        mut root: DMat4,
        mut local: DMat4,
        depth: usize,
    ) -> Result<()> {
        if depth > 128 {
            return Err(invalid("frame nesting exceeds 128"));
        }
        let mut blocks = Vec::new();
        while !input.0.is_empty() {
            let mut block = input.block()?;
            match block.kind.to_ascii_lowercase().as_str() {
                "template" => {}
                "header" => {
                    let _major = block.data.int()?;
                    let _minor = block.data.int()?;
                    if (block.data.int()? == 0) != self.binary {
                        return Err(invalid("mixed text and binary Header"));
                    }
                }
                "frametransformmatrix" => {
                    let matrix = block.data.matrix()?;
                    if depth <= 1 {
                        root = matrix;
                    } else {
                        local *= matrix;
                    }
                }
                "material" => {
                    let m = self.material(block.data)?;
                    self.materials.insert(block.label.to_owned(), m);
                }
                _ => blocks.push(block),
            }
        }
        for block in blocks {
            match block.kind.to_ascii_lowercase().as_str() {
                "frame" | "frameroot" => self.visit(block.data, root, local, depth + 1)?,
                "mesh" => {
                    self.mesh_count += 1;
                    let mut b = self.geometry(block.data)?;
                    for v in &mut b.vertices {
                        v.position = (local * v.position.extend(1.)).truncate();
                    }
                    let first = self.mesh.vertices.len();
                    b.append(&mut self.mesh)?;
                    for v in &mut self.mesh.vertices[first..] {
                        v.position = (root * v.position.extend(1.)).truncate();
                        if !v.position.is_finite() {
                            return Err(invalid("invalid frame transform"));
                        }
                    }
                }
                _ => self.unknown(block.kind),
            }
        }
        Ok(())
    }

    fn material(&mut self, mut data: Cursor<'_>) -> Result<Material> {
        let [r, g, b] = data.rgb()?;
        let color = [r, g, b, data.channel()?];
        let power = data.f32()?;
        let specular = data.rgb()?;
        let [er, eg, eb] = data.rgb()?;
        let mut m = Material {
            color,
            specular,
            emissive: [er, eg, eb, 255],
            specular_enabled: specular != [0; 3],
            emissive_enabled: [er, eg, eb] != [0; 3],
            ..Default::default()
        };
        m.properties
            .push(("specular_power".into(), power.to_string()));
        while !data.0.is_empty() {
            let mut block = data.block()?;
            if block.kind.eq_ignore_ascii_case("TextureFilename") {
                let texture = block.data.name()?.trim();
                if !texture.is_empty() {
                    m.daytime = Some(texture.to_owned());
                }
            } else {
                self.unknown(block.kind);
            }
        }
        Ok(m)
    }

    fn material_list(&mut self, b: &mut Builder, mut data: Cursor<'_>) -> Result<()> {
        let count = data.count()?;
        let indices = data.count()?;
        if indices != 1 && indices != b.faces.len() {
            return Err(invalid("material count does not match faces"));
        }
        let mut ids = Vec::new();
        for _ in 0..indices {
            let id = data.int()?;
            if id >= count {
                return Err(invalid("material index out of range"));
            }
            ids.push(id);
        }
        for (i, face) in b.faces.iter_mut().enumerate() {
            face.material = ids[if indices == 1 { 0 } else { i }] + b.materials.len();
        }
        for _ in 0..count {
            let mut entry = data.block()?;
            let m = match entry.kind.to_ascii_lowercase().as_str() {
                "material" => self.material(entry.data)?,
                "reference" => {
                    let name = entry.data.name()?;
                    if let Some(m) = self.materials.get(name) {
                        m.clone()
                    } else {
                        self.warn(format!("undefined XOF material {name}"));
                        Material::default()
                    }
                }
                _ => return Err(invalid("expected Material or named reference")),
            };
            b.materials.push(m);
        }
        if !data.0.is_empty() {
            return Err(invalid("unexpected material list data"));
        }
        Ok(())
    }

    fn geometry(&mut self, mut data: Cursor<'_>) -> Result<Builder> {
        let mut b = Builder {
            materials: vec![Material::default()],
            ..Default::default()
        };
        for _ in 0..data.count()? {
            b.vertices.push(MeshVertex {
                position: data.vec3()?,
                ..Default::default()
            });
        }
        for _ in 0..data.count()? {
            let n = data.count()?;
            let ids = (0..n).map(|_| data.int()).collect::<Result<Vec<_>>>()?;
            b.push_face(ids, 0, false, false)?;
        }
        while !data.0.is_empty() {
            let block = data.block()?;
            let mut part = block.data;
            match block.kind.to_ascii_lowercase().as_str() {
                "meshnormals" => normals(&mut b, part)?,
                "meshmateriallist" => self.material_list(&mut b, part)?,
                "meshtexturecoords" => {
                    let n = part.count()?;
                    let vertices = b
                        .vertices
                        .get_mut(..n)
                        .ok_or_else(|| invalid("too many mesh UVs"))?;
                    for v in vertices {
                        v.uv = DVec2::new(part.scalar()?, part.scalar()?);
                    }
                }
                "meshvertexcolors" => {
                    for _ in 0..part.count()? {
                        let id = part.int()?;
                        let color = [part.f32()?, part.f32()?, part.f32()?, part.f32()?];
                        if let Some(v) = b.vertices.get_mut(id) {
                            v.color = Some(color);
                        } else {
                            self.warn(format!("invalid vertex color index {id}"));
                        }
                    }
                }
                "meshfacewraps" => {
                    if part.int()? != b.faces.len() {
                        return Err(invalid("wrap count does not match faces"));
                    }
                    self.warn("per-face wrap is unsupported by the reference renderer".into());
                }
                "decldata" => decl_data(&mut b, part)?,
                _ => self.unknown(block.kind),
            }
        }
        Ok(b)
    }
}

fn normals(b: &mut Builder, mut data: Cursor<'_>) -> Result<()> {
    let mut values = Vec::new();
    for _ in 0..data.count()? {
        values.push(data.vec3()?.normalize_or_zero());
    }
    if data.int()? != b.faces.len() {
        return Err(invalid("normal count does not match faces"));
    }
    for f in &mut b.faces {
        if data.int()? != f.corners.len() {
            return Err(invalid("normal count does not match face corners"));
        }
        for c in &mut f.corners {
            c.normal = values.get(data.int()?).copied().unwrap_or_default();
        }
    }
    Ok(())
}

// NewXParser reads packed declaration DWORDs as float bit patterns.
fn decl_data(b: &mut Builder, mut data: Cursor<'_>) -> Result<()> {
    let mut declarations = Vec::new();
    for _ in 0..data.count()? {
        let _kind = data.int()?;
        let _method = data.int()?;
        declarations.push((data.int()?, data.int()?));
    }
    let words = data.count()?;
    if words != data.0.len() {
        return Err(invalid("incorrect DeclData DWORD count"));
    }
    let scalar = |data: &mut Cursor<'_>| -> Result<f32> { Ok(f32::from_bits(data.int()? as u32)) };
    for vertex in &mut b.vertices {
        for &(usage, channel) in &declarations {
            match usage {
                3 => {
                    vertex.normal = DVec3::new(
                        scalar(&mut data)?.into(),
                        scalar(&mut data)?.into(),
                        scalar(&mut data)?.into(),
                    )
                }
                5 => {
                    let uv = DVec2::new(scalar(&mut data)?.into(), scalar(&mut data)?.into());
                    if channel == 0 {
                        vertex.uv = uv;
                    }
                }
                10 => {
                    let diffuse = data.int()? == 0;
                    let color = [
                        scalar(&mut data)?,
                        scalar(&mut data)?,
                        scalar(&mut data)?,
                        scalar(&mut data)?,
                    ];
                    if diffuse {
                        vertex.color = Some(color);
                    }
                }
                _ => {
                    return Err(FormatError::Unsupported(format!(
                        "XOF vertex usage {usage}"
                    )));
                }
            }
        }
    }
    if !data.0.is_empty() {
        return Err(invalid("unexpected DeclData vertex data"));
    }
    if declarations.iter().any(|d| d.0 == 3) {
        for face in &mut b.faces {
            for c in &mut face.corners {
                c.normal = b.vertices[c.index].normal;
            }
        }
    }
    Ok(())
}
