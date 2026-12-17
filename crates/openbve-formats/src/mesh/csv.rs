//! CSV and B3D object reader, adapted from Studio's bve-formats/src/csv_b3d.rs.
//! C# ground truth under `reference/OpenBVE-master/source/`:
//! - `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/CSVB3D/CSVB3DFile.cs`,
//!   `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/EnumCache.cs`,
//!   `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/Enums/CSVB3D/CSVB3DKey.cs` and `reference/OpenBVE-master/source/Plugins/Formats.OpenBve/Enums/CSVB3D/CSVB3DSection.cs`
//! - `reference/OpenBVE-master/source/Plugins/Object.CsvB3d/Plugin.NewParser.cs`,
//!   `reference/OpenBVE-master/source/Plugins/Object.CsvB3d/Primitives/Cube.cs`, `reference/OpenBVE-master/source/Plugins/Object.CsvB3d/Primitives/Cylinder.cs`
//! - `reference/OpenBVE-master/source/OpenBveApi/Math/Math.cs`, `reference/OpenBVE-master/source/OpenBveApi/Objects/Glow.cs`,
//!   `reference/OpenBVE-master/source/OpenBveApi/Objects/Helpers/MeshBuilder.cs`, `reference/OpenBVE-master/source/OpenBveApi/Objects/ObjectTypes/StaticObject.cs`,
//!   `reference/OpenBVE-master/source/OpenBveApi/Objects/Mesh.cs` and `reference/OpenBVE-master/source/OpenBveApi/Textures/Textures.OpenGLWrapMode.cs`.
//!
//! Unknown directives produce diagnostics. Texture paths stay relative until
//! asset resolution. Material properties preserve text overlay instructions.
//! GenerateNormals is a legacy no-op. Missing normals use Mesh.FinalizeMesh,
//! with explicit corner normals taking priority over the flat fallback.

use super::{Builder, FormatError, Material, MeshVertex, Path, Result, StaticMesh32, finalize};
use crate::common::{BlendMode, DiagnosticWarning, GlowAttenuation};
use crate::numeric::number;
use glam::{DVec2, DVec3};
use openbve_math::{Radians64, rotate};
use std::borrow::Cow;

pub fn parse_csv(text: &str, path: &Path) -> Result<StaticMesh32> {
    parse(text, path, false)
}
pub fn parse_b3d(text: &str, path: &Path) -> Result<StaticMesh32> {
    parse(text, path, true)
}

fn cube(b: &mut Builder, s: DVec3) -> Result<()> {
    let start = b.vertices.len();
    for z in [-s.z, s.z] {
        for (x, y) in [(s.x, s.y), (s.x, -s.y), (-s.x, -s.y), (-s.x, s.y)] {
            b.vertices.push(MeshVertex {
                position: DVec3::new(x, y, z),
                ..Default::default()
            });
        }
    }
    for [a, d, c, e] in [
        [0, 1, 2, 3],
        [0, 4, 5, 1],
        [0, 3, 7, 4],
        [6, 5, 4, 7],
        [6, 7, 3, 2],
        [6, 2, 1, 5],
    ] {
        b.push_face([a, d, c, a, c, e].map(|i| i + start), 0, false, true)?;
    }
    Ok(())
}

fn cylinder(b: &mut Builder, n: usize, upper: f64, lower: f64, h: f64) -> Result<()> {
    let start = b.vertices.len();
    // Bound expansion from a single untrusted command, not the mesh's u32 index range.
    if n > 1_000_000 {
        return Err(FormatError::Invalid("excessive cylinder face count".into()));
    }
    let slope = if h == 0. {
        0.
    } else {
        ((lower.abs() - upper.abs()) / h).atan()
    };
    let step = std::f64::consts::TAU / n as f64;
    let mut angle: f64 = 0.;
    for _ in 0..n {
        let radial = DVec3::new(angle.cos(), 0., angle.sin());
        let axis = if h >= 0. { radial } else { -radial };
        let normal = rotate(axis, axis.cross(DVec3::Y), Radians64(slope));
        for (radius, y) in [(upper, h * 0.5), (lower, -h * 0.5)] {
            b.vertices.push(MeshVertex {
                position: (radial * radius.abs()).with_y(y),
                normal,
                ..Default::default()
            });
        }
        angle += step;
    }
    for i in 0..n {
        let a = start + 2 * ((i + 1) % n);
        let d = start + 2 * i;
        b.push_face([a, a + 1, d + 1, a, d + 1, d], 0, false, true)?;
    }
    // Side normals have been captured by face corners. Caps need flat normals.
    for v in &mut b.vertices[start..] {
        v.normal = DVec3::ZERO;
    }
    if n >= 3 {
        for (radius, is_lower) in [(lower, true), (upper, false)] {
            if radius <= 0. {
                continue;
            }
            let index = |i| start + if is_lower { 2 * i + 1 } else { 2 * (n - i - 1) };
            let mut ids = Vec::with_capacity(3 * (n - 1));
            for i in 2..n {
                ids.extend([index(0), index(i - 1), index(i)]);
            }
            // Cylinder.cs appends vertex 0 twice followed by vertex 1.
            ids.extend([index(0), index(0), index(1)]);
            b.push_face(ids, 0, false, true)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Transform {
    Scale(DVec3),
    Translate(DVec3),
    Rotate(DVec3, Radians64),
    Shear(DVec3, DVec3, f64),
    Mirror(DVec3, DVec3),
}

fn mirror_factors(value: DVec3) -> DVec3 {
    DVec3::select(value.cmpeq(DVec3::ZERO), DVec3::ONE, DVec3::NEG_ONE)
}
fn apply(b: &mut Builder, transform: Transform, current: bool) {
    for v in &mut b.vertices {
        let p = v.position;
        v.position = match transform {
            Transform::Translate(d) => p + d,
            Transform::Scale(s) => p * s,
            Transform::Rotate(a, t) => rotate(p, a, t),
            Transform::Shear(d, s, r) => p + s * (r * d.dot(p)),
            Transform::Mirror(m, _) => p * m,
        };
    }
    for face in &mut b.faces {
        for corner in &mut face.corners {
            let n = corner.normal;
            corner.normal = match transform {
                Transform::Translate(_) => n,
                Transform::Scale(s) => {
                    // MeshBuilder rounds the reciprocal, squared reciprocal
                    // and magnitude correction to single precision.
                    let inv = s.recip().as_vec3();
                    let u = (n * n).dot((inv * inv).as_dvec3());
                    if u == 0. {
                        n
                    } else {
                        n * inv.as_dvec3() * f64::from((n.length_squared() / u).sqrt() as f32)
                    }
                }
                Transform::Rotate(a, t) => rotate(n, a, t),
                Transform::Shear(d, s, r) => (n - d * (r * s.dot(n))).normalize_or_zero(),
                // MeshBuilder.ApplyMirror applies nZ to X. Already flushed
                // StaticObject.ApplyMirror applies it to Z instead.
                Transform::Mirror(_, m) if current => n * DVec3::new(m.x * m.z, m.y, 1.),
                Transform::Mirror(_, m) => n * m,
            };
        }
        if matches!(transform, Transform::Mirror(s, _) | Transform::Scale(s) if s.x * s.y * s.z < 0.)
        {
            face.corners.reverse();
        }
    }
}

fn tokenize(line: &str, b3d: bool) -> Option<(&str, Vec<&str>)> {
    let line = line.split(';').next()?.trim();
    if line.is_empty() {
        return None;
    }
    let parts = if b3d {
        line.split_once(char::is_whitespace)
    } else {
        line.split_once(',')
    };
    let (command, rest) = parts.unwrap_or((line, ""));
    let command = command.trim().trim_start_matches('[').split(']').next()?;
    // GetNextRawValue joins untrimmed fields, including spaces after commas.
    let mut args = if parts.is_some() {
        rest.split(',').collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    // CSVB3DFile resizes at the last populated field. A row consisting
    // entirely of commas retains all its explicit empty fields.
    if let Some(i) = args.iter().rposition(|s| !s.trim().is_empty()) {
        args.truncate(i + 1);
    }
    Some((command, args))
}

// EnumCache.TryParse retries names without underscores. Only normalize
// command and enum tokens so texture names and overlay text remain intact.
fn enum_name(s: &str) -> String {
    let mut name = s.trim().to_ascii_lowercase();
    name.retain(|c| c != '_');
    name
}

fn canonical(s: &str) -> String {
    let name = enum_name(s);
    match name.as_str() {
        "createmeshbuilder" => "meshbuilder",
        "addvertex" => "vertex",
        "addface" => "face",
        "addface2" => "face2",
        "settexturecoordinates" => "coordinates",
        "setdecaltransparentcolor" => "transparent",
        "loadtexture" => "load",
        "loadlightmap" => "lightmap",
        "setblendmode" | "setblendingmode" | "blendingmode" => "blendmode",
        "enablecrossfading" => "crossfading",
        "setcolor"
        | "setcolorall"
        | "setemissivecolor"
        | "setemissivecolorall"
        | "setwrapmode"
        | "settext"
        | "settextcolor"
        | "settextpadding"
        | "setbackgroundcolor" => &name[3..],
        _ => &name,
    }
    .into()
}

fn known(s: &str) -> bool {
    matches!(
        s,
        "meshbuilder"
            | "texture"
            | "vertex"
            | "face"
            | "face2"
            | "color"
            | "colorall"
            | "emissivecolor"
            | "emissivecolorall"
            | "coordinates"
            | "transparent"
            | "blendmode"
            | "wrapmode"
            | "lightmap"
            | "text"
            | "textcolor"
            | "backgroundcolor"
            | "textpadding"
            | "crossfading"
            | "disableshadowcasting"
            | "load"
            | "cylinder"
            | "cube"
            | "translate"
            | "translateall"
            | "rotate"
            | "rotateall"
            | "scale"
            | "scaleall"
            | "shear"
            | "shearall"
            | "mirror"
            | "mirrorall"
            | "generatenormals"
    )
}

fn new_builder() -> Builder {
    Builder {
        materials: vec![Material::default()],
        ..Default::default()
    }
}

fn parse(text: &str, path: &Path, b3d: bool) -> Result<StaticMesh32> {
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut lines = text
        .lines()
        .enumerate()
        .map(|(i, s)| (i + 1, Cow::Borrowed(s)))
        .collect::<Vec<_>>();
    let mut mesh = StaticMesh32::default();
    let mut prior = Vec::new();
    let mut b = new_builder();
    let mut normal_count = 0;
    let mut cursor = 0;
    while cursor < lines.len() {
        let (line, source) = std::mem::take(&mut lines[cursor]);
        cursor += 1;
        let Some((name, mut args)) = tokenize(&source, b3d) else {
            continue;
        };
        let key = canonical(name);
        if !b3d && lines.len() < 1000 {
            // Multi-column objects append trailing columns as a second run.
            if let Some(i) = (3..args.len()).find(|&i| known(&canonical(args[i]))) {
                lines.push((line, Cow::Owned(args[i..].join(","))));
                args.truncate(i);
            }
        }
        let fail = |msg: &str| FormatError::parse(path, line, 1, format!("{name}: {msg}"));
        let mut warn = |msg: &str| {
            mesh.warnings.push(DiagnosticWarning {
                path: path.to_owned(),
                line,
                column: 1,
                message: format!("{name}: {msg}"),
            })
        };
        let arg = |i: usize| args.get(i).copied().unwrap_or_default().trim();
        let num = |i: usize, default: f64| -> Result<f64> {
            if i >= args.len() {
                Ok(default)
            } else if arg(i).is_empty() {
                Ok(0.)
            } else {
                number(arg(i)).ok_or_else(|| fail(&format!("invalid number at argument {}", i + 1)))
            }
        };
        let index = |i: usize| -> Result<usize> {
            let value = number(arg(i)).ok_or_else(|| fail("invalid index"))?;
            if !(0.0..=f64::from(u32::MAX)).contains(&value) {
                return Err(fail("index outside u32 range"));
            }
            Ok(value.round_ties_even() as usize)
        };
        let vec3 =
            |i| -> Result<DVec3> { Ok(DVec3::new(num(i, 0.)?, num(i + 1, 0.)?, num(i + 2, 0.)?)) };
        let color = |warn: &mut dyn FnMut(&str)| {
            let mut rgba = [0, 0, 0, 255];
            for (i, c) in rgba.iter_mut().enumerate() {
                if !arg(i).is_empty() {
                    match number(arg(i)) {
                        Some(v) if (0.0..=255.0).contains(&v) => *c = v.round_ties_even() as u8,
                        invalid => {
                            warn(&format!("invalid color at argument {}", i + 1));
                            // TryParseByteVb6 saturates RGB. Invalid alpha is opaque.
                            if i != 3 && invalid.is_some_and(|v| v.round_ties_even() >= 0.) {
                                *c = 255;
                            }
                        }
                    }
                }
            }
            rgba
        };
        let all = key.ends_with("all");
        let current = b.materials.len() - 1;
        match key.as_str() {
            "meshbuilder" => {
                prior.push(b);
                b = new_builder();
                normal_count = 0;
            }
            "texture" | "generatenormals" => {}
            "vertex" => {
                // CSVB3DFile.GetVector3 reports an invalid component and
                // retains the zero returned by TryParseDoubleVb6.
                let mut vector = |base| {
                    DVec3::from_array(std::array::from_fn(|i| {
                        num(base + i, 0.).unwrap_or_else(|_| {
                            warn(&format!("invalid number at argument {}", base + i + 1));
                            0.
                        })
                    }))
                };
                b.vertices.push(MeshVertex {
                    position: vector(0),
                    ..Default::default()
                });
                // Plugin.NewParser tracks a separate normal list, to which
                // Cube and Cylinder do not append. Its length is always at
                // most the vertex count. Primitive corners are already captured.
                b.vertices[normal_count].normal = vector(3).normalize_or_zero();
                normal_count += 1;
            }
            "face" | "face2" => {
                let ids = (0..args.len()).map(index).collect::<Result<Vec<_>>>()?;
                b.push_face(ids, current, key == "face2", false)
                    .map_err(|e| fail(&e.to_string()))?;
            }
            "cube" | "cylinder" if args.is_empty() => {
                if key == "cube" {
                    warn("missing cube dimensions");
                }
            }
            "cube" => cube(&mut b, vec3(0)?)?,
            "cylinder" => {
                let n = num(0, 0.)? as usize;
                if n < 2 {
                    warn("invalid face count, defaulting to 8");
                }
                cylinder(
                    &mut b,
                    if n < 2 { 8 } else { n },
                    num(1, 1.)?,
                    num(2, 1.)?,
                    num(3, 1.)?,
                )?;
            }
            "color" | "colorall" | "emissivecolor" | "emissivecolorall" => {
                if args.is_empty() {
                    warn("missing color");
                    continue;
                }
                let value = color(&mut warn);
                let assign = |m: &mut Material| {
                    if key.starts_with("emissive") {
                        m.emissive = value;
                        m.emissive_enabled = true;
                    } else {
                        m.color = value
                    }
                };
                if all {
                    for prev in &mut prior {
                        prev.materials.iter_mut().for_each(assign);
                    }
                }
                b.materials.iter_mut().for_each(assign);
                b.materials.push(Material::default());
            }
            "load" => {
                let texture = |i| (!arg(i).is_empty()).then(|| arg(i).to_owned());
                for m in &mut b.materials {
                    m.daytime = texture(0);
                    m.nighttime = texture(1);
                }
            }
            "lightmap" => b.materials[current].lightmap = Some(arg(0).to_owned()),
            "coordinates" => {
                let v = b
                    .vertices
                    .get_mut(index(0)?)
                    .ok_or_else(|| fail("UV index out of range"))?;
                v.uv = DVec2::new(num(1, 0.)?, num(2, 0.)?);
                if args.len() >= 4 {
                    v.light_uv = Some(DVec2::new(num(3, 0.)?, num(4, 0.)?));
                }
            }
            "transparent" => {
                if args.is_empty() {
                    warn("missing color key");
                    continue;
                }
                let [r, g, blue, _] = color(&mut warn);
                for m in &mut b.materials {
                    m.transparent_color = Some([r, g, blue]);
                }
            }
            "blendmode" => {
                let blend = match enum_name(arg(0)).as_str() {
                    "" if args.is_empty() => BlendMode::Normal,
                    "normal" | "0" => BlendMode::Normal,
                    "additive" | "glow" | "1" => BlendMode::Additive,
                    _ => {
                        warn("invalid blend mode, keeping previous settings");
                        continue;
                    }
                };
                // GetBlendMode uses double.TryParse rather than the VB6
                // prefix parser used for geometry. Failure disables attenuation.
                let distance = match arg(1).parse::<f64>() {
                    Ok(d) if d.is_finite() => d,
                    _ if arg(1).is_empty() => 0.,
                    _ => {
                        warn("invalid glow half-distance, disabling attenuation");
                        0.
                    }
                };
                let mut attenuation = match enum_name(arg(2)).as_str() {
                    "none" | "0" => GlowAttenuation::None,
                    "divisionexponent2" | "divideexponent2" | "1" => {
                        GlowAttenuation::DivideExponent2
                    }
                    "divisionexponent4" | "divideexponent4" | "2" | "" => {
                        GlowAttenuation::DivideExponent4
                    }
                    _ => {
                        warn("invalid glow mode, using DivisionExponent4");
                        GlowAttenuation::DivideExponent4
                    }
                };
                let half = if distance <= 0. || attenuation == GlowAttenuation::None {
                    attenuation = GlowAttenuation::None;
                    0
                } else {
                    distance.clamp(1., 4095.).round_ties_even() as u16
                };
                for m in &mut b.materials {
                    m.blend = blend;
                    m.glow_attenuation = attenuation;
                    m.glow_half_distance = half;
                }
            }
            "wrapmode" => {
                let repeat = match enum_name(arg(0)).as_str() {
                    "" if args.is_empty() => [false, false],
                    "clampclamp" | "0" => [false, false],
                    "clamprepeat" | "1" => [false, true],
                    "repeatclamp" | "2" => [true, false],
                    "repeatrepeat" | "3" => [true, true],
                    _ => {
                        warn("invalid wrap mode, keeping previous settings");
                        continue;
                    }
                };
                b.materials[current].wrap = Some(repeat);
            }
            "crossfading" | "disableshadowcasting" => {
                // GetNextBool rejects even well-formed arguments in this
                // snapshot. Preserve the intent alongside a compatibility warning.
                warn(
                    "reference GetNextBool rejects this flag, retaining its authored value as metadata",
                );
                if key == "crossfading" {
                    for m in &mut b.materials {
                        m.properties.push((key.clone(), args.join(",")));
                    }
                } else {
                    b.materials[current].properties.push((key, args.join(",")));
                }
            }
            "text" | "textpadding" | "textcolor" | "backgroundcolor" => {
                b.materials[current].properties.push((key, args.join(",")))
            }
            _ if known(&key) => {
                let v = vec3(0)?;
                let transform = match key.trim_end_matches("all") {
                    "translate" => Transform::Translate(v),
                    "scale" => {
                        if v.cmpeq(DVec3::ZERO).any() {
                            warn("zero scale component replaced by one");
                        }
                        Transform::Scale(DVec3::select(v.cmpeq(DVec3::ZERO), DVec3::ONE, v))
                    }
                    "rotate" => Transform::Rotate(
                        v.try_normalize().unwrap_or(DVec3::X),
                        Radians64(num(3, 0.)?.to_radians()),
                    ),
                    "shear" => Transform::Shear(v, vec3(3)?, num(6, 0.)?),
                    "mirror" => Transform::Mirror(
                        mirror_factors(v),
                        mirror_factors(if args.len() < 4 { v } else { vec3(3)? }),
                    ),
                    _ => return Err(fail("unknown transform")),
                };
                apply(&mut b, transform, true);
                if all {
                    for prev in &mut prior {
                        apply(prev, transform, false);
                    }
                }
            }
            _ => warn("unknown object directive"),
        }
    }
    prior.push(b);
    finalize(prior, mesh)
}
