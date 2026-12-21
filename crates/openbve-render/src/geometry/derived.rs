//! Derived geometry & LOD cache blobs (`MBVEDRV1`) and the Railway Geometry Protection Whitelist.
//!
//! Caches welded local vertices, optional lightmap UVs, indices, 64-vertex / 126-triangle meshlets
//! with bounding spheres & AABBs, and up to 3 safe edge-collapse LOD tiers while exempting
//! safety-critical and ultra-thin railway geometry from destructive simplification.

use super::{
    GeometryError, Lod, MeshAtlas, Meshlet, Packed, VERTEX_WORDS, compute_inferred_wrap, optimize,
};
use glam::Vec3;
use openbve_formats::{
    BlendMode, Material, StaticMesh32,
    derived_cache::{DerivedBucket, DerivedKey, DerivedStore},
};
use std::collections::HashMap;

/// Schema version for encoded `DerivedGeometry` binary blobs.
pub const DERIVED_GEOM_SCHEMA_VERSION: u32 = 1;
/// Policy version for the Railway Geometry Protection Whitelist and LOD edge-collapse rules.
pub const LOD_POLICY_VERSION: u32 = 1;
/// Thin catenary wire / dropper / narrow pole threshold (3 cm).
pub const THIN_WIRE_LIMIT_METERS: f32 = 0.03;
/// Coplanar station decal / lettering thickness threshold (15 mm).
pub const COPLANAR_DECAL_LIMIT_METERS: f32 = 0.015;

const DERIVED_GEOM_MAGIC: [u8; 4] = *b"MBVG";

/// Semantic role hint supplied by route/train loaders when known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MeshRole {
    #[default]
    General = 0,
    CabInterior = 1,
    Rail = 2,
    Signal = 3,
    CatenaryOrPole = 4,
    DecalOrSign = 5,
}

/// Specific Railway Geometry Protection Whitelist reason exempting a batch from LOD collapse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ProtectionReason {
    CabInterior = 1,
    Rail = 2,
    Signal = 3,
    ThinCatenaryOrPole = 4,
    CoplanarDecalOrSign = 5,
}

impl ProtectionReason {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => None,
            1 => Some(Self::CabInterior),
            2 => Some(Self::Rail),
            3 => Some(Self::Signal),
            4 => Some(Self::ThinCatenaryOrPole),
            5 => Some(Self::CoplanarDecalOrSign),
            _ => None,
        }
    }
}

/// Cached per-material-batch meshlets and LOD tiers in local vertex/index coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedBatch {
    pub source_batch: usize,
    pub double_sided: bool,
    pub protected: bool,
    pub protection: Option<ProtectionReason>,
    pub lods: Vec<Lod>,
}

/// Self-contained derived mesh ready to be appended into any `MeshAtlas` by rebasing offsets.
#[derive(Clone, Debug, PartialEq)]
pub struct DerivedGeometry {
    pub vertices: Vec<u32>,
    pub light_uv: Option<Vec<u32>>,
    pub indices: Vec<u32>,
    pub inferred_wrap: [bool; 2],
    pub batches: Vec<DerivedBatch>,
}

/// Classify explicit semantic role and source filename/path tokens against the railway whitelist.
pub fn classify_hint(role: MeshRole, source_hint: Option<&str>) -> Option<ProtectionReason> {
    match role {
        MeshRole::CabInterior => return Some(ProtectionReason::CabInterior),
        MeshRole::Rail => return Some(ProtectionReason::Rail),
        MeshRole::Signal => return Some(ProtectionReason::Signal),
        MeshRole::CatenaryOrPole => return Some(ProtectionReason::ThinCatenaryOrPole),
        MeshRole::DecalOrSign => return Some(ProtectionReason::CoplanarDecalOrSign),
        MeshRole::General => {}
    }
    let hint = source_hint?.to_ascii_lowercase();
    let has_any = |tokens: &[&str]| tokens.iter().any(|tok| hint.contains(tok));
    if has_any(&["cab", "panel", "cockpit", "driver_view", "interior"]) {
        return Some(ProtectionReason::CabInterior);
    }
    if has_any(&[
        "rail",
        "sleeper",
        "track",
        "turnout",
        "switch",
        "frog",
        "checkrail",
    ]) {
        return Some(ProtectionReason::Rail);
    }
    if has_any(&["signal", "sig_", "aspect", "semaphore", "beacon", "balise"]) {
        return Some(ProtectionReason::Signal);
    }
    if has_any(&[
        "catenary",
        "wire",
        "ohl",
        "ole",
        "overhead",
        "dropper",
        "pantograph",
        "pole",
        "mast",
        "gantry",
        "cantilever",
        "insulator",
        "contact",
    ]) {
        return Some(ProtectionReason::ThinCatenaryOrPole);
    }
    if has_any(&[
        "decal",
        "letter",
        "sign",
        "logo",
        "label",
        "sticker",
        "drm",
        "pids",
        "nameplate",
        "poster",
        "wayfind",
        "exit_",
    ]) {
        return Some(ProtectionReason::CoplanarDecalOrSign);
    }
    None
}

/// Geometric inspection for unlabeled `General` batches:
/// - Exempts thin `<= 3 cm` catenary wires, droppers, and narrow poles at any 3D orientation.
/// - Exempts coplanar `< 15 mm` station decals/lettering (thin slabs, rotated decals, alpha-cutout
///   or non-ground planar signs) while still allowing large opaque ground planes and chunky scenery
///   to simplify safely up to 3 LOD tiers.
pub(super) fn classify_batch_geometry(
    faces: &[[u32; 3]],
    packed: &[Packed],
    material: Option<&Material>,
) -> Option<ProtectionReason> {
    if faces.is_empty() {
        return None;
    }
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut positions = Vec::new();
    let mut seen = HashMap::<u32, ()>::new();
    let mut ref_normal = Vec3::ZERO;
    let mut mean_normal = Vec3::ZERO;

    for &[a, b, c] in faces {
        let pa = packed[a as usize].position();
        let pb = packed[b as usize].position();
        let pc = packed[c as usize].position();
        for (idx, p) in [(a, pa), (b, pb), (c, pc)] {
            if seen.insert(idx, ()).is_none() {
                min = min.min(p);
                max = max.max(p);
                positions.push(p);
            }
        }
        let n = (pb - pa).cross(pc - pa);
        if n.length_squared() > 1e-12 {
            if ref_normal == Vec3::ZERO {
                ref_normal = n;
            }
            if n.dot(ref_normal) < 0.0 {
                mean_normal -= n;
            } else {
                mean_normal += n;
            }
        }
    }
    if positions.is_empty() {
        return None;
    }

    let size = (max - min).abs();
    let mut extents = [size.x, size.y, size.z];
    extents.sort_by(f32::total_cmp);
    let [e0, e1, e2] = extents;

    // 1. Principal-axis cross-section check for thin <= 3 cm wires, droppers, and narrow poles.
    let center = (min + max) * 0.5;
    let mut va = positions[0];
    let mut max_d2 = -1.0f32;
    for &p in &positions {
        let d2 = p.distance_squared(center);
        if d2 > max_d2 {
            max_d2 = d2;
            va = p;
        }
    }
    let mut vb = va;
    max_d2 = -1.0;
    for &p in &positions {
        let d2 = p.distance_squared(va);
        if d2 > max_d2 {
            max_d2 = d2;
            vb = p;
        }
    }
    let span_vec = vb - va;
    let axial_span = span_vec.length();
    if axial_span >= 0.05 {
        let axis = span_vec / axial_span;
        let helper = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let u = axis.cross(helper).normalize_or_zero();
        let w = axis.cross(u).normalize_or_zero();
        let (mut min_u, mut max_u) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_w, mut max_w) = (f32::INFINITY, f32::NEG_INFINITY);
        for &p in &positions {
            let rel = p - va;
            let pu = rel.dot(u);
            let pw = rel.dot(w);
            min_u = min_u.min(pu);
            max_u = max_u.max(pu);
            min_w = min_w.min(pw);
            max_w = max_w.max(pw);
        }
        let span_u = (max_u - min_u).abs();
        let span_w = (max_w - min_w).abs();
        let cross_max = span_u.max(span_w);
        let cross_min = span_u.min(span_w);
        let eps = 5e-4;
        if cross_max <= THIN_WIRE_LIMIT_METERS + eps
            || (cross_min <= THIN_WIRE_LIMIT_METERS + eps
                && axial_span >= 6.0 * cross_max.max(1e-4)
                && cross_max <= 0.06)
        {
            return Some(ProtectionReason::ThinCatenaryOrPole);
        }
    }

    // 2. Coplanar < 15 mm station decals / lettering check (works at any orientation).
    if e2 >= 0.02 && mean_normal.length_squared() > 1e-12 {
        let n = mean_normal.normalize();
        let (mut min_n, mut max_n) = (f32::INFINITY, f32::NEG_INFINITY);
        for &p in &positions {
            let d = p.dot(n);
            min_n = min_n.min(d);
            max_n = max_n.max(d);
        }
        let planar_thickness = (max_n - min_n).abs();
        if planar_thickness < COPLANAR_DECAL_LIMIT_METERS {
            let is_alpha_or_decal_material = material.is_some_and(|m| {
                m.transparent_color.is_some()
                    || m.transparency_texture.is_some()
                    || m.blend != BlendMode::Normal
                    || m.color[3] < 255
            });
            let is_thin_nonzero_slab = planar_thickness > 1e-4;
            let is_vertical_or_small_sign =
                (e2 <= 6.0 && e1 <= 6.0) || (n.y.abs() < 0.7 && e2 <= 12.0);
            if is_thin_nonzero_slab || is_alpha_or_decal_material || is_vertical_or_small_sign {
                return Some(ProtectionReason::CoplanarDecalOrSign);
            }
        }
    }

    let _ = e0;
    None
}

/// Content-addressed derived cache key for a mesh with explicit decode/LOD policy parameters.
pub fn derived_geometry_key(
    content_blake3: [u8; 32],
    role: MeshRole,
    legacy_lighting: bool,
    allow_lods: bool,
    consolidate_materials: bool,
) -> DerivedKey {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"MBVEDRV1-GEOM-PARAMS");
    hasher.update(&[
        role as u8,
        u8::from(legacy_lighting),
        u8::from(allow_lods),
        u8::from(consolidate_materials),
    ]);
    DerivedKey {
        schema_version: DERIVED_GEOM_SCHEMA_VERSION,
        asset_content_blake3: content_blake3,
        params_hash: *hasher.finalize().as_bytes(),
        lod_policy_version: LOD_POLICY_VERSION,
    }
}

/// Load a `DerivedGeometry` blob from `store` when present and intact, or build,
/// persist, and return it on a cache miss or corrupt self-heal.
pub fn build_or_load_derived_geometry(
    store: Option<&DerivedStore>,
    key: Option<DerivedKey>,
    mesh: &StaticMesh32,
    role: MeshRole,
    source_hint: Option<&str>,
    allow_lods: bool,
    consolidate_materials: bool,
) -> Result<DerivedGeometry, GeometryError> {
    if let (Some(store), Some(key)) = (store, key)
        && let Some(bytes) = store.get(DerivedBucket::Geometry, &key)
        && let Some(decoded) = DerivedGeometry::decode(&bytes)
    {
        return Ok(decoded);
    }
    let built = DerivedGeometry::build(mesh, role, source_hint, allow_lods, consolidate_materials)?;
    if let (Some(store), Some(key)) = (store, key) {
        let encoded = built.encode();
        let _ = store.put(DerivedBucket::Geometry, &key, &encoded);
    }
    Ok(built)
}

impl DerivedGeometry {
    /// Build welded vertices, 64-vertex/126-triangle meshlets with bounding spheres & AABBs,
    /// and up to 3 safe edge-collapse LOD tiers obeying the Railway Geometry Protection Whitelist.
    pub fn build(
        mesh: &StaticMesh32,
        role: MeshRole,
        source_hint: Option<&str>,
        allow_lods: bool,
        consolidate_materials: bool,
    ) -> Result<Self, GeometryError> {
        let limit = u32::MAX as usize / 4;
        if mesh.indices.is_empty()
            || !mesh.indices.len().is_multiple_of(3)
            || mesh
                .indices
                .iter()
                .any(|&v| v as usize >= mesh.vertices.len())
        {
            return Err(GeometryError::InvalidMesh);
        }
        if mesh.indices.len() > limit / 3 || mesh.vertices.len() > limit / VERTEX_WORDS {
            return Err(GeometryError::Capacity);
        }

        let mut ranges: Vec<(usize, std::ops::Range<usize>, bool)> = Vec::new();
        let mut cursor = 0u32;
        for (index, b) in mesh.batches.iter().enumerate() {
            let end = b
                .first_index
                .checked_add(b.index_count)
                .ok_or(GeometryError::InvalidMesh)?;
            if b.first_index != cursor
                || end as usize > mesh.indices.len()
                || b.index_count == 0
                || !b.index_count.is_multiple_of(3)
            {
                return Err(GeometryError::InvalidMesh);
            }
            if consolidate_materials
                && mesh.controllers.is_empty()
                && let Some((source, indices, double)) = ranges.last_mut()
                && *double == b.double_sided
                && mesh.batches[*source].material == b.material
            {
                indices.end = end as usize;
            } else {
                ranges.push((index, cursor as usize..end as usize, b.double_sided));
            }
            cursor = end;
        }
        if ranges.is_empty() {
            ranges.push((0, 0..mesh.indices.len(), false));
        } else if cursor as usize != mesh.indices.len() {
            return Err(GeometryError::InvalidMesh);
        }

        let inferred_wrap = compute_inferred_wrap(mesh);
        let packed = mesh
            .vertices
            .iter()
            .map(Packed::new)
            .collect::<Result<Vec<_>, _>>()?;
        let hint_protection = classify_hint(role, source_hint);

        let mut local = MeshAtlas::default();
        let mut welded = HashMap::new();
        let mut ids = vec![None; packed.len()];
        let mut batches = Vec::with_capacity(ranges.len());

        for (source_batch, range, double_sided) in ranges {
            let mut faces: Vec<[u32; 3]> = mesh.indices[range]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|a| a.map(|v| *welded.entry(packed[v as usize]).or_insert(v)))
                .collect();
            let material = mesh.batches.get(source_batch).map(|b| &b.material);
            let protection =
                hint_protection.or_else(|| classify_batch_geometry(&faces, &packed, material));
            let protected = protection.is_some();
            let full_only = !allow_lods || protected;

            let mut lods = Vec::with_capacity(if full_only { 1 } else { 3 });
            loop {
                optimize::reorder(&mut faces);
                lods.push(local.append_level(&faces, &packed, &mut ids));
                if full_only || lods.len() == 3 {
                    break;
                }
                let coarse = optimize::simplify(&faces, &packed);
                if coarse.len() >= faces.len() || coarse.is_empty() {
                    break;
                }
                faces = coarse;
            }
            batches.push(DerivedBatch {
                source_batch,
                double_sided,
                protected,
                protection,
                lods,
            });
        }

        Ok(Self {
            vertices: local.vertices,
            light_uv: local.light_uv,
            indices: local.indices,
            inferred_wrap,
            batches,
        })
    }

    /// Encode into a compact deterministic little-endian binary payload.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            32 + self.vertices.len() * 4
                + self.indices.len() * 4
                + self.light_uv.as_ref().map_or(0, |v| v.len() * 4),
        );
        out.extend_from_slice(&DERIVED_GEOM_MAGIC);
        out.extend_from_slice(&DERIVED_GEOM_SCHEMA_VERSION.to_le_bytes());
        out.push(u8::from(self.inferred_wrap[0]));
        out.push(u8::from(self.inferred_wrap[1]));
        out.push(u8::from(self.light_uv.is_some()));
        out.push(0);
        out.extend_from_slice(&(self.vertices.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.indices.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.batches.len() as u32).to_le_bytes());
        for &w in &self.vertices {
            out.extend_from_slice(&w.to_le_bytes());
        }
        if let Some(uv) = &self.light_uv {
            out.extend_from_slice(&(uv.len() as u32).to_le_bytes());
            for &w in uv {
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
        for &idx in &self.indices {
            out.extend_from_slice(&idx.to_le_bytes());
        }
        for batch in &self.batches {
            out.extend_from_slice(&(batch.source_batch as u32).to_le_bytes());
            out.push(u8::from(batch.double_sided));
            out.push(u8::from(batch.protected));
            out.push(batch.protection.map_or(0, |p| p as u8));
            out.push(0);
            out.extend_from_slice(&(batch.lods.len() as u32).to_le_bytes());
            for lod in &batch.lods {
                out.extend_from_slice(&lod.first_index.to_le_bytes());
                out.extend_from_slice(&lod.index_count.to_le_bytes());
                out.extend_from_slice(&(lod.meshlets.len() as u32).to_le_bytes());
                for m in &lod.meshlets {
                    out.extend_from_slice(&m.first_index.to_le_bytes());
                    out.extend_from_slice(&m.index_count.to_le_bytes());
                    out.extend_from_slice(&m.vertex_count.to_le_bytes());
                    for v in [
                        m.min.x, m.min.y, m.min.z, m.max.x, m.max.y, m.max.z, m.center.x,
                        m.center.y, m.center.z, m.radius,
                    ] {
                        out.extend_from_slice(&v.to_bits().to_le_bytes());
                    }
                }
            }
        }
        out
    }

    /// Decode a binary payload produced by `Self::encode`, validating all bounds and counts.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut cur = Reader::new(bytes);
        if cur.read_bytes(4)? != DERIVED_GEOM_MAGIC {
            return None;
        }
        if cur.read_u32()? != DERIVED_GEOM_SCHEMA_VERSION {
            return None;
        }
        let wrap_u = cur.read_u8()? != 0;
        let wrap_v = cur.read_u8()? != 0;
        let has_light_uv = cur.read_u8()? != 0;
        let _pad = cur.read_u8()?;
        let vertex_words = cur.read_u32()? as usize;
        let index_count = cur.read_u32()? as usize;
        let batch_count = cur.read_u32()? as usize;
        if !vertex_words.is_multiple_of(VERTEX_WORDS) || !index_count.is_multiple_of(3) {
            return None;
        }
        let vertex_count = vertex_words / VERTEX_WORDS;
        let vertices = cur.read_u32_vec(vertex_words)?;
        let light_uv = if has_light_uv {
            let uv_words = cur.read_u32()? as usize;
            if uv_words != vertex_count.checked_mul(2)? {
                return None;
            }
            Some(cur.read_u32_vec(uv_words)?)
        } else {
            None
        };
        let indices = cur.read_u32_vec(index_count)?;
        if indices.iter().any(|&i| i as usize >= vertex_count) {
            return None;
        }
        let mut batches = Vec::with_capacity(batch_count.min(4096));
        for _ in 0..batch_count {
            let source_batch = cur.read_u32()? as usize;
            let double_sided = cur.read_u8()? != 0;
            let protected = cur.read_u8()? != 0;
            let protection = ProtectionReason::from_u8(cur.read_u8()?);
            let _pad = cur.read_u8()?;
            let lod_count = cur.read_u32()? as usize;
            if lod_count == 0 || lod_count > 8 {
                return None;
            }
            let mut lods = Vec::with_capacity(lod_count);
            for _ in 0..lod_count {
                let first_index = cur.read_u32()?;
                let lod_indices = cur.read_u32()?;
                let end = first_index.checked_add(lod_indices)? as usize;
                if end > indices.len() || !lod_indices.is_multiple_of(3) {
                    return None;
                }
                let meshlet_count = cur.read_u32()? as usize;
                let mut meshlets = Vec::with_capacity(meshlet_count.min(4096));
                for _ in 0..meshlet_count {
                    let m_first = cur.read_u32()?;
                    let m_count = cur.read_u32()?;
                    let m_verts = cur.read_u32()?;
                    if m_first.checked_add(m_count)? as usize > indices.len()
                        || !m_count.is_multiple_of(3)
                    {
                        return None;
                    }
                    let min = Vec3::new(cur.read_f32()?, cur.read_f32()?, cur.read_f32()?);
                    let max = Vec3::new(cur.read_f32()?, cur.read_f32()?, cur.read_f32()?);
                    let center = Vec3::new(cur.read_f32()?, cur.read_f32()?, cur.read_f32()?);
                    let radius = cur.read_f32()?;
                    if !min.is_finite()
                        || !max.is_finite()
                        || !center.is_finite()
                        || !radius.is_finite()
                        || radius < 0.0
                    {
                        return None;
                    }
                    meshlets.push(Meshlet {
                        first_index: m_first,
                        index_count: m_count,
                        vertex_count: m_verts,
                        min,
                        max,
                        center,
                        radius,
                    });
                }
                lods.push(Lod {
                    first_index,
                    index_count: lod_indices,
                    meshlets,
                });
            }
            batches.push(DerivedBatch {
                source_batch,
                double_sided,
                protected,
                protection,
                lods,
            });
        }
        if !cur.is_empty() {
            return None;
        }
        Some(Self {
            vertices,
            light_uv,
            indices,
            inferred_wrap: [wrap_u, wrap_v],
            batches,
        })
    }
}

struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }
    fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    fn read_bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.buf.len() < n {
            return None;
        }
        let (head, tail) = self.buf.split_at(n);
        self.buf = tail;
        Some(head)
    }
    fn read_u8(&mut self) -> Option<u8> {
        Some(self.read_bytes(1)?[0])
    }
    fn read_u32(&mut self) -> Option<u32> {
        let b = self.read_bytes(4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn read_f32(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.read_u32()?))
    }
    fn read_u32_vec(&mut self, count: usize) -> Option<Vec<u32>> {
        let byte_len = count.checked_mul(4)?;
        let raw = self.read_bytes(byte_len)?;
        Some(
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use openbve_formats::MeshVertex;

    /// Build a subdivided closed box `(sx, sy, sz)` with `(nx, ny)` grid cells per face so edge
    /// collapse has plenty of interior vertices whenever the whitelist does NOT protect it.
    fn subdivided_slab(sx: f64, sy: f64, sz: f64, div: u32) -> StaticMesh32 {
        let mut mesh = StaticMesh32::default();
        let n = div + 1;
        // Front face (z = 0) and back face (z = sz) to create a true 3D slab of thickness `sz`.
        for (layer, z) in [0.0, sz].into_iter().enumerate() {
            let base = mesh.vertices.len() as u32;
            for iy in 0..n {
                for ix in 0..n {
                    mesh.vertices.push(MeshVertex {
                        position: DVec3::new(
                            sx * (ix as f64 / div as f64),
                            sy * (iy as f64 / div as f64),
                            z,
                        ),
                        normal: DVec3::new(0.0, 0.0, if layer == 0 { -1.0 } else { 1.0 }),
                        ..Default::default()
                    });
                }
            }
            for iy in 0..div {
                for ix in 0..div {
                    let i = base + iy * n + ix;
                    if layer == 0 {
                        mesh.indices
                            .extend([i, i + n, i + 1, i + 1, i + n, i + n + 1]);
                    } else {
                        mesh.indices
                            .extend([i, i + 1, i + n, i + 1, i + n + 1, i + n]);
                    }
                }
            }
        }
        mesh
    }

    #[test]
    fn railway_whitelist_protects_thin_wires_decals_cab_rails_and_signals() -> anyhow::Result<()> {
        // 1. Thin 1 cm catenary wire (25 m long, 1 cm x 1 cm cross-section, unlabeled General role).
        let wire_1cm = subdivided_slab(25.0, 0.01, 0.01, 10);
        let derived_wire = DerivedGeometry::build(&wire_1cm, MeshRole::General, None, true, false)?;
        assert!(derived_wire.batches[0].protected);
        assert_eq!(
            derived_wire.batches[0].protection,
            Some(ProtectionReason::ThinCatenaryOrPole)
        );
        assert_eq!(derived_wire.batches[0].lods.len(), 1);
        assert_eq!(
            derived_wire.batches[0].lods[0].index_count as usize,
            wire_1cm.indices.len()
        );

        // 2. Coplanar 2 mm station decal (1.2 m x 0.4 m x 2 mm, unlabeled General role).
        let decal_2mm = subdivided_slab(1.2, 0.4, 0.002, 10);
        let derived_decal =
            DerivedGeometry::build(&decal_2mm, MeshRole::General, None, true, false)?;
        assert!(derived_decal.batches[0].protected);
        assert_eq!(
            derived_decal.batches[0].protection,
            Some(ProtectionReason::CoplanarDecalOrSign)
        );
        assert_eq!(derived_decal.batches[0].lods.len(), 1);
        assert_eq!(
            derived_decal.batches[0].lods[0].index_count as usize,
            decal_2mm.indices.len()
        );

        // 3. Chunky generic station wall (12 m x 8 m x 1.5 m): NOT protected -> up to 3 LOD tiers!
        let chunky = subdivided_slab(12.0, 8.0, 1.5, 10);
        let derived_chunky = DerivedGeometry::build(&chunky, MeshRole::General, None, true, false)?;
        assert!(!derived_chunky.batches[0].protected);
        assert_eq!(derived_chunky.batches[0].lods.len(), 3);
        assert!(
            derived_chunky.batches[0].lods[2].index_count
                < derived_chunky.batches[0].lods[0].index_count
        );

        // 4. Same chunky geometry tagged as CabInterior, Rail, or Signal MUST stay 100% unsimplified.
        for (role, expected) in [
            (MeshRole::CabInterior, ProtectionReason::CabInterior),
            (MeshRole::Rail, ProtectionReason::Rail),
            (MeshRole::Signal, ProtectionReason::Signal),
        ] {
            let derived = DerivedGeometry::build(&chunky, role, None, true, false)?;
            assert!(derived.batches[0].protected);
            assert_eq!(derived.batches[0].protection, Some(expected));
            assert_eq!(derived.batches[0].lods.len(), 1);
            assert_eq!(
                derived.batches[0].lods[0].index_count as usize,
                chunky.indices.len()
            );
        }
        Ok(())
    }

    #[test]
    fn derived_geometry_cache_roundtrip_is_byte_identical_and_self_heals() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = DerivedStore::open(dir.path().join("derived"));
        let mesh = subdivided_slab(12.0, 8.0, 1.5, 10);
        let key = derived_geometry_key([0x77; 32], MeshRole::General, false, true, false);

        // Cold build + store.
        let cold = build_or_load_derived_geometry(
            Some(&store),
            Some(key),
            &mesh,
            MeshRole::General,
            None,
            true,
            false,
        )?;
        assert_eq!(store.stats().geom_misses, 1);
        assert_eq!(store.stats().geom_hits, 0);

        // Warm load must be 100% identical down to meshlets, spheres, AABBs, vertices, and indices.
        let warm = build_or_load_derived_geometry(
            Some(&store),
            Some(key),
            &mesh,
            MeshRole::General,
            None,
            true,
            false,
        )?;
        assert_eq!(store.stats().geom_hits, 1);
        assert_eq!(cold, warm);

        // Verify bounding sphere encloses every meshlet vertex.
        for lod in &warm.batches[0].lods {
            for m in &lod.meshlets {
                assert!(m.radius > 0.0 && m.radius.is_finite());
                let slice =
                    &warm.indices[m.first_index as usize..(m.first_index + m.index_count) as usize];
                for &idx in slice {
                    let base = idx as usize * VERTEX_WORDS;
                    let p = Vec3::new(
                        f32::from_bits(warm.vertices[base]),
                        f32::from_bits(warm.vertices[base + 1]),
                        f32::from_bits(warm.vertices[base + 2]),
                    );
                    assert!(p.distance(m.center) <= m.radius + 1e-4);
                }
            }
        }

        // Appending into an already-populated MeshAtlas rebases cleanly and matches direct insert.
        let mut atlas_direct = MeshAtlas::default();
        let mut atlas_cached = MeshAtlas::default();
        let seed = subdivided_slab(1.0, 1.0, 1.0, 2);
        atlas_direct.insert(&seed)?;
        atlas_cached.insert(&seed)?;
        let direct_batches = atlas_direct.insert(&mesh)?;
        let cached_batches = atlas_cached.append_derived(&warm)?;
        assert_eq!(atlas_direct.vertex_words(), atlas_cached.vertex_words());
        assert_eq!(atlas_direct.indices(), atlas_cached.indices());
        assert_eq!(direct_batches, cached_batches);

        // Corrupt the cached file -> self-heals cleanly on next load!
        let path = store.entry_path(DerivedBucket::Geometry, &key);
        std::fs::write(&path, b"corrupted")?;
        let healed = build_or_load_derived_geometry(
            Some(&store),
            Some(key),
            &mesh,
            MeshRole::General,
            None,
            true,
            false,
        )?;
        assert_eq!(healed, cold);
        assert!(store.stats().corrupt_heals >= 1);
        assert!(path.is_file());
        Ok(())
    }
}
