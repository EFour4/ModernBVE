//! Renderer-independent static geometry. Positions retain +X right, +Y up,
//! +Z forward and winding stays in the source coordinate system.
//!
//! C# sources: `reference/OpenBVE-master/source/OpenBveApi/Objects/Mesh.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/MeshFace.cs` and
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/Helpers/MeshBuilder.cs`.
//! Adapted Studio's bve-formats/src/mesh.rs and csv_b3d.rs. OpenBVE stores
//! normals on face corners, so only vertices shared across distinct normals
//! are split when packing the final single-index buffer.

use crate::common::{FormatError, Material, MaterialBatch, MeshVertex, StaticMesh32};
use crate::encoding::{TextEncoding, read_text};
use glam::DVec3;
use std::{collections::HashMap, path::Path};

mod csv;
pub mod loksim;
mod x;
pub use csv::{parse_b3d, parse_csv};
pub use x::{parse_x, parse_x_with_encoding};

type Result<T> = std::result::Result<T, FormatError>;

impl StaticMesh32 {
    /// Object.CsvB3d/Plugin.NewParser.cs:276 and OpenBveApi MeshBuilder.cs:89.
    /// This runs on the loaded prototype, before the renderer deduplicates
    /// identical images. Keep explicit flags when the option is off.
    pub fn apply_legacy_lighting(&mut self, source: &Path, enabled: bool) {
        if !enabled
            || !source
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("b3d"))
        {
            return;
        }
        for batch in &mut self.batches {
            let m = &mut batch.material;
            if m.daytime.as_deref().is_some_and(|s| !s.trim().is_empty())
                && m.nighttime.as_deref().is_some_and(|s| !s.trim().is_empty())
            {
                m.disable_lighting = true;
            }
        }
    }
}

pub fn read_mesh(path: &Path) -> Result<StaticMesh32> {
    read_mesh_with_encoding(path, None)
}

/// Read a static object by extension. Resolve material references relative
/// to their declaring file. In-memory parsers instead retain authored paths.
pub fn read_mesh_with_encoding(
    path: &Path,
    explicit: Option<TextEncoding>,
) -> Result<StaticMesh32> {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "csv" | "b3d" => {
            let parse = if extension == "csv" {
                parse_csv
            } else {
                parse_b3d
            };
            resolve_materials(parse(&read_text(path, explicit)?.text, path)?, path)
        }
        "x" => x::read_x(path, explicit, 0),
        "l3dobj" | "l3dgrp" | "loksim3d" => loksim::read_with_options(path, explicit, &[]),
        _ => Err(FormatError::Unsupported(format!(
            "object extension {extension}"
        ))),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn texture_name(target: &Path) -> Result<String> {
    target
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| FormatError::Path {
            path: target.to_owned(),
            message: "texture path cannot be represented as UTF-8".into(),
        })
}

fn resolve_materials(mut mesh: StaticMesh32, path: &Path) -> Result<StaticMesh32> {
    use crate::{DiagnosticWarning, vfs::combine_literal_file};
    let mut cache = HashMap::<String, String>::new();
    for batch in &mut mesh.batches {
        let m = &mut batch.material;
        for name in [
            &mut m.daytime,
            &mut m.nighttime,
            &mut m.lightmap,
            &mut m.transparency_texture,
        ]
        .into_iter()
        .flatten()
        {
            if let Some(resolved) = cache.get(name) {
                name.clone_from(resolved);
                continue;
            }
            let target = combine_literal_file(parent(path), name)?.0;
            if !target.is_file() {
                mesh.warnings.push(DiagnosticWarning {
                    path: path.to_owned(),
                    line: 1,
                    column: 1,
                    message: format!("missing material texture {name}"),
                });
            }
            let resolved = texture_name(&target)?;
            cache.insert(name.clone(), resolved.clone());
            *name = resolved;
        }
    }
    Ok(mesh)
}

#[derive(Clone, Copy)]
struct Corner {
    index: usize,
    normal: DVec3,
}

struct Face {
    corners: Vec<Corner>,
    triangles: bool,
    double_sided: bool,
    material: usize,
}

#[derive(Default)]
struct Builder {
    vertices: Vec<MeshVertex>,
    faces: Vec<Face>,
    materials: Vec<Material>,
}

fn index32(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| FormatError::Invalid("mesh exceeds 32-bit buffer limits".into()))
}

impl Builder {
    fn push_face(
        &mut self,
        indices: impl IntoIterator<Item = usize>,
        material: usize,
        double_sided: bool,
        triangles: bool,
    ) -> Result<()> {
        let corners = indices
            .into_iter()
            .map(|index| {
                let v = self.vertices.get(index).ok_or_else(|| {
                    FormatError::Invalid(format!("face vertex {index} out of bounds"))
                })?;
                Ok(Corner {
                    index,
                    normal: v.normal,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if corners.len() < 3 || (triangles && !corners.len().is_multiple_of(3)) {
            return Err(FormatError::Invalid("invalid face size".into()));
        }
        self.faces.push(Face {
            corners,
            triangles,
            double_sided,
            material,
        });
        Ok(())
    }

    fn append(self, mesh: &mut StaticMesh32) -> Result<()> {
        if self.faces.is_empty() {
            return Ok(());
        }
        let base = mesh.vertices.len();
        let count = self.vertices.len();
        index32(base.saturating_add(count))?;
        for v in &self.vertices {
            if !v.position.is_finite()
                || !v.uv.is_finite()
                || v.light_uv.is_some_and(|x| !x.is_finite())
                || !v.normal.is_finite()
                || v.color.is_some_and(|x| !x.into_iter().all(f32::is_finite))
            {
                return Err(FormatError::Invalid("non-finite vertex data".into()));
            }
        }
        mesh.vertices.extend(self.vertices);
        let mut assigned = vec![false; count];
        let mut splits = HashMap::new();
        let mut previous = None;
        for face in self.faces {
            let [a, b, c, ..] = face.corners.as_slice() else {
                return Err(FormatError::Invalid("short face".into()));
            };
            let point = |corner: &Corner| mesh.vertices[base + corner.index].position;
            let cross = (point(b) - point(a)).cross(point(c) - point(a));
            let flat = cross
                .try_normalize()
                .unwrap_or(DVec3::Y)
                .as_vec3()
                .as_dvec3();
            let mut ids = Vec::with_capacity(face.corners.len());
            for corner in face.corners {
                let normal = if corner.normal == DVec3::ZERO {
                    flat
                } else {
                    corner.normal
                };
                if !normal.is_finite() {
                    return Err(FormatError::Invalid("non-finite face normal".into()));
                }
                let mut id = base + corner.index;
                if !assigned[corner.index] {
                    mesh.vertices[id].normal = normal;
                    assigned[corner.index] = true;
                } else if mesh.vertices[id].normal != normal {
                    let key = (id, normal.to_array().map(f64::to_bits));
                    id = *splits.entry(key).or_insert_with(|| {
                        let mut v = mesh.vertices[id];
                        v.normal = normal;
                        mesh.vertices.push(v);
                        mesh.vertices.len() - 1
                    });
                }
                ids.push(index32(id)?);
            }
            let key = (face.material, face.double_sided);
            if previous != Some(key) {
                let material = self.materials.get(face.material).ok_or_else(|| {
                    FormatError::Invalid(format!("material {} out of bounds", face.material))
                })?;
                mesh.batches.push(MaterialBatch {
                    first_index: index32(mesh.indices.len())?,
                    index_count: 0,
                    double_sided: face.double_sided,
                    material: material.clone(),
                });
                previous = Some(key);
            }
            if face.triangles {
                mesh.indices.extend(ids);
            } else {
                for edge in ids[1..].windows(2) {
                    mesh.indices.extend([ids[0], edge[0], edge[1]]);
                }
            }
            if let Some(batch) = mesh.batches.last_mut() {
                batch.index_count = index32(mesh.indices.len())? - batch.first_index;
            }
        }
        Ok(())
    }
}

fn finalize(builders: Vec<Builder>, mut mesh: StaticMesh32) -> Result<StaticMesh32> {
    for b in builders {
        b.append(&mut mesh)?;
    }
    // Mesh.FinalizeMesh considers all referenced UVs for each implicit wrap.
    let mut wrap = [false; 2];
    for &index in &mesh.indices {
        let uv = mesh.vertices[index as usize].uv;
        wrap[0] |= !(0.0..=1.0).contains(&uv.x);
        wrap[1] |= !(0.0..=1.0).contains(&uv.y);
    }
    for batch in &mut mesh.batches {
        batch.material.wrap.get_or_insert(wrap);
    }
    Ok(mesh)
}
