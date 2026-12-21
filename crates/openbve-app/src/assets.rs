use anyhow::{Context, Result};
use glam::DVec3;
use openbve_formats::{
    Material, RawImageRgba8, StaticMesh32,
    animated::{
        AnimatedCollection, AnimationFrame, AnimationInstance, ObjectBlock, TextureOverride,
        load_animated,
    },
    mesh::read_mesh,
    route::{Object, RailId, Route},
    texture::TextureSlot,
    train::Consist,
    vfs::AssetVfs,
};
use openbve_math::{BlockIndex, Orientation64, Radians64, WorldPos64};
use openbve_render::{
    Draw, ImageId, MaterialState, Placement, Pose, Surface, TextureCacheKey,
    geometry::{
        DerivedGeometry, MeshAtlas, MeshRole, Meshlet, build_or_load_derived_geometry,
        derived_geometry_key,
    },
};
mod background;
mod cab;
mod instruments;
pub use instruments::Instruments;
mod environment;
mod placements;
mod signals;
mod traffic;
pub const PAGE_MARGIN: f64 = 250.;
/// LibRender2/Shadows/Shadows.cs reserves 150 m for overhanging casters.
const CASTER_MARGIN: f64 = 150.;

pub fn page_reserve(viewing: f64) -> f64 {
    PAGE_MARGIN + viewing * 0.5
}

pub fn travel_margin(viewing: f64) -> f64 {
    PAGE_MARGIN.max(viewing * 0.375)
}

/// Track distance in metres. Options.cs defaults to 600 and enforces at
/// least 200. Bound the streamed page to the launcher's largest preset.
#[derive(Clone, Copy, Debug)]
pub struct ViewingDistance(f64);
impl ViewingDistance {
    pub fn new(metres: u32) -> Self {
        Self(f64::from(metres.clamp(200, 3200)))
    }
    pub fn metres(self) -> f64 {
        self.0
    }
    // The sky model was sized for a 220 m corridor. Preserve its angular
    // proportions and move the far plane with it for longer sight lines.
    fn sky_scale(self) -> f64 {
        (self.0 / 220.).max(1.)
    }
    pub fn far_plane(self) -> f64 {
        1000. * self.sky_scale()
    }
}
impl Default for ViewingDistance {
    fn default() -> Self {
        Self::new(600)
    }
}
pub use environment::Inputs;
#[cfg(test)]
use environment::darkness;
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct Assets {
    traffic: Vec<traffic::Service>,
    viewing: ViewingDistance,
    foreground: bool,
    background: Vec<Part>,
    background_is_dark: bool,
    cab: Vec<Instance>,
    interiors: HashMap<usize, Vec<Instance>>,
    models: HashMap<PathBuf, Vec<Arc<Model>>>,
    textures: Textures,
    timetables: HashMap<i32, [Option<ImageId>; 2]>,
    timetable_paths: HashMap<usize, PathBuf>,
    objects: Option<AssetVfs>,
    scenery: Vec<(f64, Pose, PathBuf)>,
    spans: Vec<[f64; 2]>,
    signals: Vec<signals::SignalHead<Arc<Model>>>,
    cars: Vec<Option<(PathBuf, bool)>>,
}

#[derive(Clone)]
struct Part {
    meshlet: Meshlet,
    color: [u8; 4],
    material: MaterialState,
}

struct Model {
    declaration: Option<Box<ObjectBlock>>,
    states: Vec<Vec<Part>>,
}

/// Cap individual pinned animated scenery display textures so giant PSD doors,
/// buildings or animated trains cannot crowd out the player's own exterior.
/// 1 Mpx covers PIDS screens (e.g. 1264x711), clocks and signal aspects.
const MAX_PINNED_DISPLAY_TEXELS: u64 = 1_048_576;
/// Keep ultra-wide train strips (e.g. 16296x466) in detail rather than focus
/// so their padded array layers do not displace trackside buildings.
const MAX_FOCUS_TEXELS: u64 = 4_194_304;

/// Collect every station in the page's travel corridor (plus one station
/// before and after) so dynamic route maps (DRM) stay full-res across page
/// handovers without pulling in stations kilometres away on long sight lines.
fn active_station_names(route: &Route, center: f64, travel: f64) -> Vec<String> {
    if route.stations.is_empty() {
        return Vec::new();
    }
    let lo = route
        .stations
        .partition_point(|s| s.position.0 < center - travel)
        .saturating_sub(1);
    let hi = (route
        .stations
        .partition_point(|s| s.position.0 <= center + travel)
        + 1)
    .min(route.stations.len());
    route.stations[lo..hi]
        .iter()
        .map(|s| s.name.trim().to_lowercase())
        .filter(|s| s.chars().count() >= 2)
        .collect()
}

fn is_destination_bank(model: &Model) -> bool {
    use openbve_formats::script::{Instruction, Variable};
    model
        .declaration
        .as_ref()
        .and_then(|d| d.state_function.as_ref())
        .is_some_and(|program| {
            program
                .instructions()
                .contains(&Instruction::Query(Variable::TrainDestination))
        })
}

fn is_animated_display(model: &Model) -> bool {
    let Some(decl) = model.declaration.as_deref() else {
        return false;
    };
    if is_destination_bank(model) {
        return false;
    }
    decl.state_function.is_some() || decl.texture_shift.iter().any(Option::is_some)
}

#[derive(Clone, Default)]
pub struct LoadReport {
    pub missing: Vec<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl LoadReport {
    fn failed(&mut self, name: &str, error: &(dyn std::error::Error + 'static)) {
        let mut current = Some(error);
        while let Some(cause) = current {
            if cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                self.missing.push(name.to_owned());
                return;
            }
            current = cause.source();
        }
        self.errors.push(format!("{name}: {error}"));
    }
}

#[derive(Default)]
struct Textures {
    sources: HashMap<u32, Arc<Path>>,
    speakers: HashMap<PathBuf, Vec<Arc<crate::sound::world::Speaker>>>,
    legacy_lighting: bool,
    skip_image_cache: bool,
    report: LoadReport,
    missing_states: std::collections::BTreeMap<(PathBuf, String), Vec<usize>>,
    images: Vec<RawImageRgba8>,
    image_keys: Vec<Option<TextureCacheKey>>,
    ids: HashMap<TextureKey, Option<ImageId>>,
    cache: PageCache,
    prototypes: HashMap<(PathBuf, [bool; 2]), Vec<Part>>,
}

/// Thread-safe session source cache shared across streamed pages, station
/// jumps, and F3/F4 camera repositions within a single route session. Never
/// shared between routes, and never retains page-local image IDs, GPU handles,
/// or animation clocks.
#[derive(Clone, Default)]
pub(super) struct PageCache {
    inner: Arc<Mutex<SessionCache>>,
}

#[derive(Default)]
struct SessionCache {
    exterior: Option<Arc<ExteriorCache>>,
    meshes: HashMap<(PathBuf, bool), (u64, usize, Arc<StaticMesh32>)>,
    animated: HashMap<(PathBuf, bool), (u64, usize, Arc<AnimatedCollection>)>,
    images: HashMap<TextureKey, (u64, RawImageRgba8)>,
    tick: u64,
    mesh_bytes: usize,
    mesh_limit: usize,
    image_bytes: usize,
    image_limit: usize,
}

fn mesh_size_bytes(mesh: &StaticMesh32) -> usize {
    std::mem::size_of_val(mesh.vertices.as_slice())
        + std::mem::size_of_val(mesh.indices.as_slice())
        + std::mem::size_of_val(mesh.batches.as_slice())
}

fn animated_size_bytes(collection: &AnimatedCollection) -> usize {
    collection
        .objects
        .iter()
        .chain(collection.sounds.iter().filter_map(|s| s.object.as_ref()))
        .flat_map(|o| o.states.iter().flatten())
        .map(mesh_size_bytes)
        .sum::<usize>()
        .max(256)
}

impl SessionCache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.saturating_add(1);
        self.tick
    }
    fn evict_meshes(&mut self, needed: usize) {
        while self.mesh_bytes.saturating_add(needed) > self.mesh_limit {
            let oldest_mesh = self
                .meshes
                .iter()
                .min_by_key(|(_, (tick, _, _))| *tick)
                .map(|(k, (tick, _, _))| (*tick, k.clone()));
            let oldest_anim = self
                .animated
                .iter()
                .min_by_key(|(_, (tick, _, _))| *tick)
                .map(|(k, (tick, _, _))| (*tick, k.clone()));
            match (oldest_mesh, oldest_anim) {
                (Some((mt, mk)), Some((at, _))) if mt <= at => {
                    if let Some((_, bytes, _)) = self.meshes.remove(&mk) {
                        self.mesh_bytes = self.mesh_bytes.saturating_sub(bytes);
                    }
                }
                (_, Some((_, ak))) => {
                    if let Some((_, bytes, _)) = self.animated.remove(&ak) {
                        self.mesh_bytes = self.mesh_bytes.saturating_sub(bytes);
                    }
                }
                (Some((_, mk)), None) => {
                    if let Some((_, bytes, _)) = self.meshes.remove(&mk) {
                        self.mesh_bytes = self.mesh_bytes.saturating_sub(bytes);
                    }
                }
                (None, None) => break,
            }
        }
    }
    fn evict_images(&mut self, needed: usize) {
        while self.image_bytes.saturating_add(needed) > self.image_limit {
            let Some(oldest) = self
                .images
                .iter()
                .min_by_key(|(_, (tick, _))| *tick)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((_, image)) = self.images.remove(&oldest) {
                self.image_bytes = self.image_bytes.saturating_sub(image.rgba.len());
            }
        }
    }
}

impl PageCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, SessionCache> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn configure(&self, budget: u64) {
        let mut cache = self.lock();
        cache.image_limit = (budget / 4).min(1024 << 20) as usize;
        cache.mesh_limit = (budget / 8).min(256 << 20) as usize;
        cache.evict_images(0);
        cache.evict_meshes(0);
    }
    fn image_limit(&self) -> usize {
        self.lock().image_limit
    }
    fn exterior(&self, legacy_lighting: bool) -> Option<Arc<ExteriorCache>> {
        self.lock()
            .exterior
            .as_ref()
            .filter(|e| e.legacy_lighting == legacy_lighting)
            .cloned()
    }
    fn set_exterior(&self, ext: Arc<ExteriorCache>) {
        self.lock().exterior = Some(ext);
    }
    fn get_image(&self, key: &TextureKey) -> Option<RawImageRgba8> {
        let mut cache = self.lock();
        let tick = cache.next_tick();
        let (entry_tick, image) = cache.images.get_mut(key)?;
        *entry_tick = tick;
        Some(image.clone())
    }
    fn put_image(&self, key: TextureKey, image: RawImageRgba8) {
        let bytes = image.rgba.len();
        let mut cache = self.lock();
        if bytes == 0 || bytes > cache.image_limit || cache.images.contains_key(&key) {
            return;
        }
        cache.evict_images(bytes);
        let tick = cache.next_tick();
        cache.image_bytes = cache.image_bytes.saturating_add(bytes);
        cache.images.insert(key, (tick, image));
    }
    fn get_mesh(&self, path: &Path, legacy_lighting: bool) -> Option<Arc<StaticMesh32>> {
        let mut cache = self.lock();
        let tick = cache.next_tick();
        let (entry_tick, _, mesh) = cache.meshes.get_mut(&(path.to_owned(), legacy_lighting))?;
        *entry_tick = tick;
        Some(Arc::clone(mesh))
    }
    fn put_mesh(&self, path: PathBuf, legacy_lighting: bool, mesh: Arc<StaticMesh32>) {
        let bytes = mesh_size_bytes(&mesh);
        let mut cache = self.lock();
        let key = (path, legacy_lighting);
        if bytes > cache.mesh_limit || cache.meshes.contains_key(&key) {
            return;
        }
        cache.evict_meshes(bytes);
        let tick = cache.next_tick();
        cache.mesh_bytes = cache.mesh_bytes.saturating_add(bytes);
        cache.meshes.insert(key, (tick, bytes, mesh));
    }
    fn get_animated(&self, path: &Path, legacy_lighting: bool) -> Option<Arc<AnimatedCollection>> {
        let mut cache = self.lock();
        let tick = cache.next_tick();
        let (entry_tick, _, collection) = cache
            .animated
            .get_mut(&(path.to_owned(), legacy_lighting))?;
        *entry_tick = tick;
        Some(Arc::clone(collection))
    }
    fn put_animated(&self, path: PathBuf, legacy_lighting: bool, col: Arc<AnimatedCollection>) {
        let bytes = animated_size_bytes(&col);
        let mut cache = self.lock();
        let key = (path, legacy_lighting);
        if bytes > cache.mesh_limit || cache.animated.contains_key(&key) {
            return;
        }
        cache.evict_meshes(bytes);
        let tick = cache.next_tick();
        cache.mesh_bytes = cache.mesh_bytes.saturating_add(bytes);
        cache.animated.insert(key, (tick, bytes, col));
    }
    #[cfg(test)]
    fn exterior_atlas_indices(&self) -> Option<usize> {
        self.lock()
            .exterior
            .as_ref()
            .map(|e| e.atlas.indices().len())
    }
    #[cfg(test)]
    fn cached_bytes(&self) -> usize {
        let cache = self.lock();
        let ext_bytes = cache.exterior.as_ref().map_or(0, |ext| {
            std::mem::size_of_val(ext.atlas.vertex_words())
                + std::mem::size_of_val(ext.atlas.indices())
                + ext
                    .images
                    .as_ref()
                    .map_or(0, |imgs| imgs.iter().map(|i| i.rgba.len()).sum::<usize>())
        });
        cache.image_bytes + cache.mesh_bytes + ext_bytes
    }
    #[cfg(test)]
    fn clear_exterior_images(&self) {
        if let Some(ext) = self.lock().exterior.as_mut() {
            Arc::make_mut(ext).images = None;
        }
    }
}

// The consist never changes within a route session. Keeping it at the
// beginning of each CPU atlas preserves meshlet offsets and image IDs, even
// when the rest of the page changes. No GPU handles or animation clocks.
#[derive(Clone)]
struct ExteriorCache {
    legacy_lighting: bool,
    sources: HashMap<u32, Arc<Path>>,
    atlas: MeshAtlas,
    models: HashMap<PathBuf, Vec<Arc<Model>>>,
    cars: Vec<Option<(PathBuf, bool)>>,
    ids: HashMap<TextureKey, Option<ImageId>>,
    images: Option<Vec<RawImageRgba8>>,
    image_keys: Vec<Option<TextureCacheKey>>,
    report: LoadReport,
}

impl ExteriorCache {
    fn restore_images(&self, foreground: bool) -> Option<Vec<RawImageRgba8>> {
        if let Some(images) = &self.images {
            return Some(images.clone());
        }
        // Sign banks can decode to several GiB. Reuse their immutable
        // geometry and re-decode the image slots in original ID order on
        // background workers instead of retaining unbounded pixel data.
        let mut keys: Vec<_> = self
            .ids
            .iter()
            .filter_map(|(key, id)| id.map(|i| (i.0, key)))
            .collect();
        keys.sort_unstable_by_key(|(id, _)| *id);
        let workers = if foreground {
            openbve_rhi::hardware::loading_workers()
        } else {
            openbve_rhi::hardware::workers()
        };
        std::thread::scope(|scope| {
            let mut jobs = Vec::new();
            for chunk in keys.chunks(keys.len().div_ceil(workers).max(1)) {
                jobs.push(
                    std::thread::Builder::new()
                        .name("train-textures".into())
                        .spawn_scoped(scope, move || {
                            if !foreground {
                                openbve_rhi::hardware::background();
                            }
                            chunk
                                .iter()
                                .map(|(_, key)| {
                                    Material {
                                        daytime: Some(key.path.clone()),
                                        transparent_color: key.key,
                                        transparent_bmp_only: false,
                                        transparency_texture: key.mask.clone(),
                                        ..Default::default()
                                    }
                                    .load_texture(TextureSlot::Daytime)
                                    .ok()
                                    .flatten()
                                })
                                .collect::<Option<Vec<_>>>()
                        })
                        .ok()?,
                );
            }
            let mut images = Vec::with_capacity(keys.len());
            for job in jobs {
                images.extend(job.join().ok()??);
            }
            Some(images)
        })
    }
}

#[derive(Hash, Eq, PartialEq, Clone)]
struct TextureKey {
    path: String,
    mask: Option<String>,
    key: Option<[u8; 3]>,
}

impl Textures {
    // A single missing sign state may be referenced on dozens of lines
    // in a file included by every car. Keep every location and reference
    // count, but issue a single F9 entry for each missing source.
    fn report_missing_states(&mut self) {
        for ((path, message), mut lines) in std::mem::take(&mut self.missing_states) {
            let count = lines.len();
            lines.sort_unstable();
            lines.dedup();
            let text = format!(
                "{}: {message} ({count} references, lines {lines:?})",
                path.display()
            );
            eprintln!("{text}");
            self.report.warnings.push(text);
        }
    }

    pub(super) fn push_image(
        &mut self,
        image: RawImageRgba8,
        key: Option<TextureCacheKey>,
    ) -> ImageId {
        let id = ImageId(self.images.len());
        self.images.push(image);
        self.image_keys.push(key);
        id
    }

    fn resolve(&mut self, material: &Material, slot: TextureSlot) -> Option<ImageId> {
        let name = match slot {
            TextureSlot::Daytime => material.daytime.as_ref()?,
            TextureSlot::Nighttime => material.nighttime.as_ref()?,
            TextureSlot::LightMap => return None,
        };
        let bmp = material
            .daytime
            .as_ref()
            .and_then(|s| Path::new(s).extension())
            .is_some_and(|e| e.eq_ignore_ascii_case("bmp"));
        let key = TextureKey {
            path: name.clone(),
            mask: material.transparency_texture.clone(),
            key: material
                .transparent_color
                .filter(|_| !material.transparent_bmp_only || bmp),
        };
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        let cached = self.cache.get_image(&key);
        let loaded = match cached {
            Some(image) => Ok(Some(image)),
            None => material.load_texture(slot),
        };
        let id = match loaded {
            Ok(Some(image)) => {
                if !self.skip_image_cache {
                    self.cache.put_image(key.clone(), image.clone());
                }
                let cache_key = openbve_formats::derived_cache::global().and_then(|store| {
                    let content = store.content_hash_for_file(Path::new(name)).ok()?;
                    let mask_hash = match &key.mask {
                        Some(mask_path) => {
                            Some(store.content_hash_for_file(Path::new(mask_path)).ok()?)
                        }
                        None => None,
                    };
                    Some(TextureCacheKey::from_source(
                        content, mask_hash, key.key, false,
                    ))
                });
                Some(self.push_image(image, cache_key))
            }
            Ok(None) => None,
            Err(error) => {
                self.report.failed(name, &error);
                eprintln!("Skipping texture {name}: {error}");
                None
            }
        };
        self.ids.insert(key, id);
        id
    }

    fn remember(&mut self, parts: &[Part], path: &Path) {
        let path: Arc<Path> = path.into();
        for p in parts {
            self.sources.insert(p.meshlet.first_index, path.clone());
        }
    }
    fn parts(
        &mut self,
        atlas: &mut MeshAtlas,
        mesh: &StaticMesh32,
        repeat: [bool; 2],
    ) -> Result<Vec<Part>> {
        self.parts_inner(atlas, mesh, repeat, false, MeshRole::General, None)
    }

    pub(super) fn parts_with_role(
        &mut self,
        atlas: &mut MeshAtlas,
        mesh: &StaticMesh32,
        repeat: [bool; 2],
        role: MeshRole,
        source_path: Option<&Path>,
    ) -> Result<Vec<Part>> {
        self.parts_inner(atlas, mesh, repeat, false, role, source_path)
    }

    pub(super) fn parts_no_shadow(
        &mut self,
        atlas: &mut MeshAtlas,
        mesh: &StaticMesh32,
        repeat: [bool; 2],
        role: MeshRole,
        source_path: Option<&Path>,
    ) -> Result<Vec<Part>> {
        self.parts_inner(atlas, mesh, repeat, true, role, source_path)
    }

    fn parts_inner(
        &mut self,
        atlas: &mut MeshAtlas,
        mesh: &StaticMesh32,
        repeat: [bool; 2],
        no_shadow: bool,
        role: MeshRole,
        source_path: Option<&Path>,
    ) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        // An authored empty prototype (e.g. null.csv) hides just this state.
        if mesh.indices.is_empty() {
            return Ok(parts);
        }
        let store = openbve_formats::derived_cache::global();
        let source_hint = source_path.and_then(|p| p.to_str());
        let derived_key = match (store.as_deref(), source_path) {
            (Some(store), Some(path)) => store
                .content_hash_for_file(path)
                .ok()
                .map(|hash| derived_geometry_key(hash, role, self.legacy_lighting, false, true)),
            _ => None,
        };
        let derived = if derived_key.is_some() {
            build_or_load_derived_geometry(
                store.as_deref(),
                derived_key,
                mesh,
                role,
                source_hint,
                false,
                true,
            )?
        } else {
            DerivedGeometry::build(mesh, role, source_hint, false, true)?
        };
        let inferred = derived.inferred_wrap;
        let batches = atlas.append_derived(&derived)?;
        for batch in batches {
            let Some(lod) = batch.lods.into_iter().next() else {
                continue;
            };
            let default = Material::default();
            let m = mesh
                .batches
                .get(batch.source_batch)
                .map_or(&default, |b| &b.material);
            let mut material = MaterialState::new(
                m,
                self.resolve(m, TextureSlot::Daytime),
                self.resolve(m, TextureSlot::Nighttime),
            );
            crate::lighting_rules::global().apply(source_path, m, &mut material);
            material.cull_back_face = !batch.double_sided;
            material.no_shadow |= no_shadow;
            let wrap = m.wrap.unwrap_or(inferred);
            material.wrap = [wrap[0] || repeat[0], wrap[1] || repeat[1]];
            parts.extend(lod.meshlets.into_iter().map(|meshlet| Part {
                meshlet,
                color: m.color,
                material,
            }));
        }
        Ok(parts)
    }

    pub(super) fn load_animated_cached(&self, path: &Path) -> Result<Arc<AnimatedCollection>> {
        if let Some(collection) = self.cache.get_animated(path, self.legacy_lighting) {
            return Ok(collection);
        }
        let mut collection = load_animated(path, None)?;
        for object in collection.objects.iter_mut().chain(
            collection
                .sounds
                .iter_mut()
                .filter_map(|s| s.object.as_mut()),
        ) {
            for (slot, source) in object.states.iter_mut().zip(&object.sources) {
                if let (Some(mesh), Some(source)) = (slot.as_mut(), source.as_deref()) {
                    mesh.apply_legacy_lighting(source, self.legacy_lighting);
                }
            }
        }
        let collection = Arc::new(collection);
        self.cache.put_animated(
            path.to_owned(),
            self.legacy_lighting,
            Arc::clone(&collection),
        );
        Ok(collection)
    }

    fn load(&mut self, atlas: &mut MeshAtlas, path: &Path, role: MeshRole) -> Result<Vec<Model>> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("animated"))
        {
            let mesh = match self.cache.get_mesh(path, self.legacy_lighting) {
                Some(mesh) => mesh,
                None => {
                    let mut mesh = read_mesh(path)?;
                    mesh.apply_legacy_lighting(path, self.legacy_lighting);
                    let mesh = Arc::new(mesh);
                    self.cache
                        .put_mesh(path.to_owned(), self.legacy_lighting, Arc::clone(&mesh));
                    mesh
                }
            };
            let parts = self.parts_with_role(atlas, &mesh, [false; 2], role, Some(path))?;
            self.remember(&parts, path);
            return Ok(vec![Model {
                declaration: None,
                states: vec![parts],
            }]);
        }
        let collection = self.load_animated_cached(path)?;

        if !collection.sounds.is_empty() {
            let speakers = collection
                .sounds
                .iter()
                .map(|s| Arc::new(crate::sound::world::Speaker::decode(s, &mut self.report)))
                .collect();
            self.speakers.insert(path.to_owned(), speakers);
        }
        for warning in &collection.warnings {
            if warning.message.starts_with("state ") && warning.message.ends_with(": missing asset")
            {
                self.missing_states
                    .entry((warning.path.clone(), warning.message.clone()))
                    .or_default()
                    .push(warning.line);
                continue;
            }
            self.report.warnings.push(format!(
                "{}:{} {}",
                warning.path.display(),
                warning.line,
                warning.message
            ));
            eprintln!(
                "{}:{} {}",
                warning.path.display(),
                warning.line,
                warning.message
            );
        }
        let objects = collection
            .objects
            .iter()
            .chain(collection.sounds.iter().filter_map(|s| s.object.as_ref()));
        let mut models = Vec::new();
        for object in objects {
            let repeat = object.declaration.texture_repeat();
            let mut states = Vec::new();
            for (slot, source) in object.states.iter().zip(&object.sources) {
                let Some(mesh) = slot.as_ref() else {
                    states.push(Vec::new());
                    continue;
                };
                let key = (
                    source.clone().context("missing animated state source")?,
                    repeat,
                );
                if let Some(parts) = self.prototypes.get(&key) {
                    states.push(parts.clone());
                } else {
                    let parts = self.parts_with_role(atlas, mesh, repeat, role, Some(&key.0))?;
                    self.remember(&parts, &key.0);
                    self.prototypes.insert(key, parts.clone());
                    states.push(parts);
                }
            }
            models.push(Model {
                declaration: Some(object.declaration.clone()),
                states,
            });
        }
        Ok(models)
    }
}

pub(crate) fn route_objects(path: &Path) -> Option<PathBuf> {
    let railway = path.ancestors().find(|p| {
        p.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("Railway"))
    })?;
    let folder = openbve_formats::vfs::combine_directory(railway, "Object")
        .ok()?
        .0;
    folder.is_dir().then_some(folder)
}

impl Assets {
    pub(super) fn set_legacy_lighting(&mut self, enabled: bool) {
        self.textures.legacy_lighting = enabled;
    }
    pub(super) fn set_foreground(&mut self, foreground: bool) {
        self.foreground = foreground;
    }
    pub(super) fn reuse_sources(&mut self, cache: PageCache, budget: u64) {
        cache.configure(budget);
        self.textures.cache = cache;
    }

    pub(super) fn finish_sources(&mut self) -> PageCache {
        self.textures.cache.clone()
    }
    pub fn with_viewing(viewing: ViewingDistance) -> Self {
        Self {
            viewing,
            ..Default::default()
        }
    }
    fn cache(&mut self, atlas: &mut MeshAtlas, path: &Path) -> bool {
        self.cache_with_role(atlas, path, MeshRole::General)
    }

    fn cache_with_role(&mut self, atlas: &mut MeshAtlas, path: &Path, role: MeshRole) -> bool {
        !self
            .models
            .entry(path.to_owned())
            .or_insert_with(|| match self.textures.load(atlas, path, role) {
                Ok(model) => model.into_iter().map(Arc::new).collect(),
                Err(error) => {
                    self.textures
                        .report
                        .failed(&path.display().to_string(), error.as_ref());
                    eprintln!("Skipping object {}: {error}", path.display());
                    Vec::new()
                }
            })
            .is_empty()
            || self.textures.speakers.contains_key(path)
    }
    pub fn load_cab(&mut self, atlas: &mut MeshAtlas, path: &Path, live_panel: bool) -> Result<()> {
        self.cab = cab::load(&mut self.textures, atlas, path, live_panel)?;
        Ok(())
    }
    pub fn load_interiors(
        &mut self,
        atlas: &mut MeshAtlas,
        consist: &Consist,
        live_panel: bool,
    ) -> Result<()> {
        for (source, car) in consist.cars.iter().enumerate() {
            if let Some(path) = car
                .interior
                .as_ref()
                .and_then(|view| view.animated.as_deref())
            {
                let entries = cab::load(&mut self.textures, atlas, path, live_panel)?;
                if !entries.is_empty() {
                    self.interiors.insert(source, entries);
                }
            }
        }
        Ok(())
    }
    pub(super) fn begin_page(&mut self, consist: Option<&Consist>) -> MeshAtlas {
        let Some(consist) = consist else {
            return MeshAtlas::default();
        };
        if let Some(cache) = self.textures.cache.exterior(self.textures.legacy_lighting)
            && let Some(images) = cache.restore_images(self.foreground)
        {
            let atlas = cache.atlas.clone();
            self.textures.sources.clone_from(&cache.sources);
            self.models.clone_from(&cache.models);
            self.cars.clone_from(&cache.cars);
            self.textures.ids.clone_from(&cache.ids);
            self.textures.images = images;
            self.textures.image_keys.clone_from(&cache.image_keys);
            self.textures.report.clone_from(&cache.report);
            return atlas;
        }
        let mut atlas = MeshAtlas::default();
        // Avoid caching decoded train exterior images twice in both
        // ExteriorCache and the route image LRU.
        self.textures.skip_image_cache = true;
        let mut fallback = Vec::new();
        for (index, car) in consist.cars.iter().enumerate() {
            let body = car
                .body
                .object
                .as_ref()
                .filter(|path| self.cache(&mut atlas, path))
                .map(|path| (path.clone(), car.body.reversed));
            if body.is_none() {
                fallback.push((index + 1).to_string());
            }
            self.cars.push(body);
        }
        // Body slots keep their source indices even after uncoupling. Append
        // three slots per source for the bogies and trailing connection.
        for car in &consist.cars {
            for (path, reversed) in [
                (&car.front_bogie.object, car.front_bogie.reversed),
                (&car.rear_bogie.object, car.rear_bogie.reversed),
                (&car.coupler.object, false),
            ] {
                let model = path
                    .as_ref()
                    .filter(|p| self.cache(&mut atlas, p))
                    .map(|p| (p.clone(), reversed));
                self.cars.push(model);
            }
        }
        if !fallback.is_empty() {
            self.textures.report.warnings.push(format!(
                "F2: using placeholder for car(s) {}. No usable exterior model in train.xml or extensions.cfg.",
                fallback.join(", ")
            ));
        }
        self.textures.skip_image_cache = false;
        self.textures.report_missing_states();
        let limit = self.textures.cache.image_limit();
        let bytes =
            std::mem::size_of_val(atlas.vertex_words()) + std::mem::size_of_val(atlas.indices());
        let pixels = self
            .textures
            .images
            .iter()
            .map(|im| im.rgba.len())
            .sum::<usize>();
        if bytes <= limit {
            let images = (pixels <= limit - bytes).then(|| self.textures.images.clone());
            self.textures.cache.set_exterior(Arc::new(ExteriorCache {
                legacy_lighting: self.textures.legacy_lighting,
                sources: self.textures.sources.clone(),
                atlas: atlas.clone(),
                models: self.models.clone(),
                cars: self.cars.clone(),
                ids: self.textures.ids.clone(),
                images,
                image_keys: self.textures.image_keys.clone(),
                report: self.textures.report.clone(),
            }));
        }
        atlas
    }
    pub fn load_route(
        &mut self,
        atlas: &mut MeshAtlas,
        r: &Route,
        path: &Path,
        center: f64,
    ) -> Result<()> {
        let route = std::path::absolute(path)?;
        let folder = route.parent().context("route folder")?;
        let objects = route_objects(folder);
        let vfs = AssetVfs::new(objects.as_deref().unwrap_or(folder))?;
        placements::populate(self, atlas, r, &vfs, center)?;
        self.load_traffic(atlas, r, center);
        let (bg, bg_dark) =
            background::load(&mut self.textures, atlas, r, &vfs, center, self.viewing)?;
        self.background = bg;
        self.background_is_dark = bg_dark;
        self.objects = Some(vfs);
        self.scenery.sort_by(|a, b| a.0.total_cmp(&b.0));
        // LibRender2/BaseRenderer.cs:693-731. An object's track origin can
        // lie far beyond its nearest face. Project all authored states'
        // bounds once on the loader, including rotated free objects.
        self.spans.clear();
        for (z, pose, path) in &self.scenery {
            let axis = r
                .track
                .follow(openbve_math::TrackDistance(*z), false)?
                .banked_pose()
                .1
                .direction;
            let basis = pose.orientation;
            let direction = DVec3::new(
                axis.dot(basis.side),
                axis.dot(basis.up),
                axis.dot(basis.direction),
            );
            let mut span = [*z, *z];
            for part in self
                .models
                .get(path)
                .into_iter()
                .flatten()
                .flat_map(|m| m.states.iter().flatten())
            {
                let low = part.meshlet.min.as_dvec3() * direction;
                let high = part.meshlet.max.as_dvec3() * direction;
                span[0] = span[0].min(z + low.min(high).element_sum());
                span[1] = span[1].max(z + low.max(high).element_sum());
            }
            self.spans.push(span);
        }
        Ok(())
    }
    pub fn load_timetables(&mut self, r: &Route, train: Option<&Path>) -> Result<()> {
        let train = train.map(AssetVfs::new).transpose()?;
        for (slot, names) in [&r.settings.timetable_day, &r.settings.timetable_night]
            .into_iter()
            .enumerate()
        {
            for (&index, name) in names {
                // Route.CsvRw/Namespaces/NonTrack/Train.cs:234-247, 288-301.
                let path = [train.as_ref(), self.objects.as_ref()]
                    .into_iter()
                    .flatten()
                    .filter_map(|vfs| vfs.file(Path::new("."), name).ok())
                    .find(|path| path.0.is_file());
                if let Some(path) = path {
                    let m = Material {
                        daytime: Some(path.0.to_string_lossy().into_owned()),
                        ..Default::default()
                    };
                    if let Some(id) = self.textures.resolve(&m, TextureSlot::Daytime) {
                        self.timetables.entry(index).or_default()[slot] = Some(id);
                        self.timetable_paths.insert(id.0, path.0);
                    }
                } else {
                    eprintln!("Missing timetable {name}");
                }
            }
        }
        Ok(())
    }
    pub fn take_images(&mut self) -> Vec<RawImageRgba8> {
        std::mem::take(&mut self.textures.images)
    }
    pub fn take_image_keys(&mut self) -> Vec<Option<TextureCacheKey>> {
        std::mem::take(&mut self.textures.image_keys)
    }
    pub fn pinned_images(&self, center: f64) -> Vec<ImageId> {
        // Walk every cab state, including those currently invisible. An ATS
        // panel change must not require a new upload to display a sharp sign.
        let mut pinned: Vec<_> = self
            .cab
            .iter()
            .chain(self.interiors.values().flatten())
            .flat_map(|entry| entry.model.states.iter().flatten())
            // The same horizon fills the screen across adjacent pages.
            // Its angular size doesn't shrink with the viewing distance.
            .chain(self.background.iter())
            .flat_map(|part| {
                [
                    part.material.day,
                    part.material.night,
                    part.material.texture_override,
                ]
            })
            .flatten()
            .chain(self.timetables.values().flatten().flatten().copied())
            .collect();
        // Pin animated platform displays (PIDS, clocks, station indicators)
        // before upload without pinning unrelated animated trains, doors or
        // buildings whose oversized sheets would starve the player's train.
        for ((_, _, path), [lo, hi]) in self.scenery.iter().zip(&self.spans) {
            if (lo - center).max(center - hi) > 120. + page_reserve(self.viewing.metres()) {
                continue;
            }
            if let Some(models) = self.models.get(path) {
                for model in models.iter().filter(|m| is_animated_display(m)) {
                    for part in model.states.iter().flatten() {
                        let m = part.material;
                        for id in [m.day, m.night, m.texture_override].into_iter().flatten() {
                            let within_cap = self.textures.images.get(id.0).is_some_and(|im| {
                                u64::from(im.width) * u64::from(im.height)
                                    <= MAX_PINNED_DISPLAY_TEXELS
                            });
                            if within_cap {
                                pinned.push(id);
                            }
                        }
                    }
                }
            }
        }
        pinned.sort_unstable_by_key(|id| id.0);
        pinned.dedup();
        pinned
    }
    /// Player train exterior and active station destination artwork. Prioritized
    /// ahead of surrounding scenery under page memory pressure while remaining
    /// gracefully downscalable on small VRAM budgets.
    pub fn train_images(&self, route: &Route, center: f64) -> Vec<ImageId> {
        let mut focus = vec![false; self.textures.images.len()];
        for (path, _) in self.cars.iter().flatten() {
            if let Some(models) = self.models.get(path) {
                for model in models {
                    if is_destination_bank(model) {
                        continue;
                    }
                    for part in model.states.iter().flatten() {
                        let m = part.material;
                        for id in [m.day, m.night, m.texture_override].into_iter().flatten() {
                            let within_cap = self.textures.images.get(id.0).is_some_and(|im| {
                                u64::from(im.width) * u64::from(im.height) <= MAX_FOCUS_TEXELS
                            });
                            if within_cap && let Some(flag) = focus.get_mut(id.0) {
                                *flag = true;
                            }
                        }
                    }
                }
            }
        }
        let travel = travel_margin(self.viewing.metres());
        let stations = active_station_names(route, center, travel);
        for (key, id) in &self.textures.ids {
            let Some(id) = id else { continue };
            let Some(flag) = focus.get_mut(id.0) else {
                continue;
            };
            if *flag {
                continue;
            }
            let path = key.path.to_lowercase();
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            if stations.iter().any(|s| {
                name.starts_with(s) || name.strip_prefix("to").is_some_and(|n| n.starts_with(s))
            }) {
                *flag = true;
            }
        }
        focus
            .into_iter()
            .enumerate()
            .filter_map(|(i, keep)| keep.then_some(ImageId(i)))
            .collect()
    }
    /// Use the material references of all nearby geometry, independent of
    /// asset names and folders. A texture shared with a far instance gets
    /// the closest instance's priority. Include the distance the player
    /// can travel until the next page takes over.
    pub fn detail_images(&self, route: &Route, center: f64) -> Vec<ImageId> {
        let mut detail = vec![false; self.textures.images.len()];
        let mut mark = |model: &Model| {
            // Large animated banks hold mutually exclusive variants. Keep
            // their active station artwork separately below.
            if is_destination_bank(model) {
                return;
            }
            for part in model.states.iter().flatten() {
                let m = part.material;
                for id in [m.day, m.night, m.texture_override].into_iter().flatten() {
                    if let Some(flag) = detail.get_mut(id.0) {
                        *flag = true
                    }
                }
            }
        };
        // Preserve close geometry along the active page's travel corridor and
        // at each stop reachable before the next normal handover.
        let travel = travel_margin(self.viewing.metres());
        let stops: Vec<_> = route
            .stations
            .iter()
            .filter_map(|s| {
                let z = s.position.0;
                ((z - center).abs() <= travel + PAGE_MARGIN).then_some(z)
            })
            .collect();
        for ((_, _, path), [lo, hi]) in self.scenery.iter().zip(&self.spans) {
            let near_center = (lo - center).max(center - hi) <= travel;
            let near_stop = |z: f64| (lo - z).max(z - hi) <= PAGE_MARGIN;
            if (near_center || stops.iter().copied().any(near_stop))
                && let Some(models) = self.models.get(path)
            {
                for m in models {
                    mark(m)
                }
            }
        }
        for (path, _) in self.cars.iter().flatten() {
            if let Some(models) = self.models.get(path) {
                for m in models {
                    mark(m)
                }
            }
        }
        self.mark_traffic(route, center, &mut mark);
        let stations = active_station_names(route, center, travel);
        for (key, id) in &self.textures.ids {
            let Some(id) = id else { continue };
            let Some(flag) = detail.get_mut(id.0) else {
                continue;
            };
            if *flag {
                continue;
            }
            let path = key.path.to_lowercase();
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            if stations.iter().any(|s| {
                name.starts_with(s) || name.strip_prefix("to").is_some_and(|n| n.starts_with(s))
            }) {
                *flag = true
            }
        }
        detail
            .into_iter()
            .enumerate()
            .filter_map(|(i, keep)| keep.then_some(ImageId(i)))
            .collect()
    }
    pub fn prewarm_keys(&self) -> Vec<openbve_render::lighting::BlasKey> {
        let mut seen = std::collections::HashSet::new();
        self.models
            .values()
            .flatten()
            .chain(self.signals.iter().flat_map(signals::SignalHead::models))
            .flat_map(|model| model.states.iter().flatten())
            .filter(|part| part.color[3] == 255 && seen.insert(part.meshlet.first_index))
            .map(|part| openbve_render::lighting::BlasKey::new(&part.meshlet, Some(part.material)))
            .collect()
    }
    pub fn playback(&mut self) -> Playback {
        self.textures.report_missing_states();
        let instances = |path: &Path, z: f64| {
            self.models
                .get(path)
                .into_iter()
                .flatten()
                .map(|model| Instance::new(model, z))
                .collect::<Vec<_>>()
        };
        Playback {
            traffic: std::mem::take(&mut self.traffic),
            sources: std::mem::take(&mut self.textures.sources),
            paths: self
                .textures
                .ids
                .iter()
                .filter_map(|(key, id)| Some((id.as_ref()?.0, key.path.clone())))
                .collect(),
            residency: Vec::new(),
            pinned: Default::default(),
            bc7_roundtrip: Default::default(),
            speakers: self
                .scenery
                .iter()
                .flat_map(|(z, pose, path)| {
                    self.textures
                        .speakers
                        .get(path)
                        .into_iter()
                        .flatten()
                        .enumerate()
                        .map(|(i, speaker)| {
                            crate::sound::world::Placement::new(*z, *pose, path, i, speaker)
                        })
                })
                .collect(),
            draw_capacity: Default::default(),
            viewing: self.viewing,
            report: std::mem::take(&mut self.textures.report),
            cab: std::mem::take(&mut self.cab),
            interiors: std::mem::take(&mut self.interiors),
            background: std::mem::take(&mut self.background),
            background_is_dark: self.background_is_dark,
            signals: self
                .signals
                .iter()
                .map(signals::SignalHead::playback)
                .collect(),
            scenery: self
                .scenery
                .iter()
                .zip(&self.spans)
                .map(|((z, p, path), &span)| (*z, *p, instances(path, *z), span))
                .collect(),
            cars: self
                .cars
                .iter()
                .map(|slot| {
                    slot.as_ref()
                        .map(|(path, reversed)| (*reversed, instances(path, 0.)))
                })
                .collect(),
            timetables: self.timetables.clone(),
            timetable_paths: self.timetable_paths.clone(),
        }
    }
}

struct Instance {
    model: Arc<Model>,
    animation: Option<RefCell<Playing>>,
}
struct Playing {
    instance: AnimationInstance<'static>,
    frame: Option<AnimationFrame>,
    last_time: Option<f64>,
}
impl Instance {
    fn new(model: &Arc<Model>, z: f64) -> Self {
        Self {
            model: Arc::clone(model),
            animation: model.declaration.as_deref().map(|d| {
                RefCell::new(Playing {
                    instance: d.clone().into_instance_at(openbve_math::TrackDistance(z)),
                    frame: None,
                    last_time: None,
                })
            }),
        }
    }
    pub(super) fn reset_animation(&mut self) {
        if let Some(animation) = &mut self.animation {
            let state = animation.get_mut();
            state.frame = None;
            state.last_time = None;
        }
    }
    fn append<'a>(
        &'a self,
        ctx: &Inputs,
        placement: Placement,
        out: &mut Vec<Draw<'a>>,
        volume: Option<&openbve_render::lighting::RayVolume>,
    ) -> Result<()> {
        let mut prior = None;
        let frame = if let Some(animation) = &self.animation {
            let mut state = animation
                .try_borrow_mut()
                .context("recursive animation update")?;
            let elapsed = state
                .last_time
                .replace(ctx.time)
                .map_or(0., |t| (ctx.time - t).max(0.));
            // CarBase.UpdateCarSectionElement forces a refresh after a jump.
            // Independent screenshots have no intervening display frames.
            let force = ctx.snapshot || state.frame.is_none();
            if !force {
                prior = state.frame;
            }
            let mut host = *ctx;
            if let Some(frame) = state
                .instance
                .update(&mut host, elapsed, force, !ctx.snapshot)?
            {
                state.frame = Some(frame);
            }
            state.frame
        } else {
            None
        };
        let index = frame.map_or(0, |f| f.state);
        let Some(parts) = self.model.states.get(index as usize) else {
            return Ok(());
        };
        let timetable = self
            .model
            .declaration
            .as_ref()
            .is_some_and(|d| d.texture_override == TextureOverride::Timetable);
        if frame.is_some_and(|f| !f.scale.is_finite() || f.scale.abs().min_element() < 1e-8) {
            return Ok(());
        }
        let translate = |mut p: Pose, frame: Option<AnimationFrame>| {
            if let Some(f) = frame {
                p.position.0 += p.orientation.transform_vector(f.translation);
                // AnimatedObject.cs:688-698. In native +Z space the GL axis
                // reflection and angle inversion cancel each other.
                if let Some(d) = self.model.declaration.as_ref() {
                    let transform = |axis: DVec3| {
                        let mut v = axis * f.scale;
                        for (i, axis) in d.rotation_axes.iter().enumerate() {
                            if f.angles[i] != 0.
                                && let Some(unit) = axis.try_normalize()
                            {
                                v = openbve_math::rotate(v, unit, Radians64(f.angles[i]));
                            }
                        }
                        p.orientation.transform_vector(v)
                    };
                    p.orientation = Orientation64 {
                        side: transform(DVec3::X),
                        up: transform(DVec3::Y),
                        direction: transform(DVec3::Z),
                    };
                }
            }
            p
        };
        let placement = match placement {
            Placement::Fixed(p) => Placement::Fixed(translate(p, frame)),
            Placement::Caster(p) => Placement::Caster(translate(p, frame)),
            Placement::Moving { current, previous } => Placement::Moving {
                current: translate(current, frame),
                // The moving car transform is only part of the velocity.
                // Re-project the same sliding door or wheel at its previous
                // local pose, unless the animation switched mesh states.
                previous: translate(previous, prior.filter(|old| old.state == index).or(frame)),
            },
            other => other,
        };
        let visible = match (volume, placement) {
            (Some(volume), Placement::Fixed(pose) | Placement::Caster(pose)) => {
                Some(volume.for_model(pose))
            }
            _ => None,
        };
        for part in parts {
            if visible.as_ref().is_some_and(|test| !test(&part.meshlet)) {
                continue;
            }
            let mut material = part.material;
            material.night_blend = ctx.night;
            if let Some(frame) = frame {
                material.texture_shift = frame.uv_shift.as_vec2().to_array();
            }
            if timetable {
                material.day = ctx.overrides[0].or(material.day);
                material.night = ctx.overrides[1].or(material.night);
            }
            out.push(Draw {
                meshlet: &part.meshlet,
                placement,
                color: part.color,
                surface: Surface::Opaque,
                mip: None,
                material: Some(material),
            });
        }
        Ok(())
    }
}

pub fn sky_changed(route: &Route, start: f64, now: f64) -> bool {
    background::active(route, start).map(std::ptr::from_ref)
        != background::active(route, now).map(std::ptr::from_ref)
}
/// State file and material V offset emitted by a cab object in a snapshot.
#[derive(Debug)]
pub struct CabGlyph {
    pub name: String,
    pub v: f32,
    pub angle_x: f64,
}
pub struct Playback {
    traffic: Vec<traffic::Service>,
    pub sources: HashMap<u32, Arc<Path>>,
    pub paths: HashMap<usize, String>,
    pub residency: Vec<openbve_render::Residency>,
    pub pinned: std::collections::HashSet<usize>,
    pub bc7_roundtrip: std::collections::HashSet<usize>,
    pub(crate) speakers: Arc<[crate::sound::world::Placement]>,
    draw_capacity: std::cell::Cell<usize>,
    viewing: ViewingDistance,
    pub report: LoadReport,
    timetable_paths: HashMap<usize, PathBuf>,
    background: Vec<Part>,
    background_is_dark: bool,
    cab: Vec<Instance>,
    interiors: HashMap<usize, Vec<Instance>>,
    scenery: Vec<(f64, Pose, Vec<Instance>, [f64; 2])>,
    signals: Vec<signals::SignalHead<Instance>>,
    cars: Vec<Option<(bool, Vec<Instance>)>>,
    timetables: HashMap<i32, [Option<ImageId>; 2]>,
}
impl Playback {
    pub fn background_is_dark(&self) -> bool {
        self.background_is_dark
    }
    /// A scenery page boundary is not a cab change. Keep the animation
    /// clocks, previous script values and damping while using the new
    /// page's geometry and texture IDs.
    pub fn continue_cab(&mut self, previous: &mut Self) {
        fn resume(current: &mut [Instance], previous: &mut [Instance]) {
            for (new, old) in current.iter_mut().zip(previous) {
                if Arc::ptr_eq(&new.model, &old.model)
                    || new.model.declaration == old.model.declaration
                {
                    std::mem::swap(&mut new.animation, &mut old.animation);
                }
            }
        }
        resume(&mut self.cab, &mut previous.cab);
        for (id, instances) in &mut self.interiors {
            if let Some(old) = previous.interiors.get_mut(id) {
                resume(instances, old);
            }
        }
        self.continue_traffic(previous);
        for (new, old) in self.cars.iter_mut().zip(&mut previous.cars) {
            if let (Some((_, current)), Some((_, prior))) = (new, old) {
                resume(current, prior);
            }
        }
    }

    /// Re-evaluate animated state and TFO schedules after jumping to a station
    /// that is already covered by the active resident page.
    pub fn reset_for_jump(&mut self) {
        for instance in self
            .cab
            .iter_mut()
            .chain(self.interiors.values_mut().flatten())
            .chain(
                self.scenery
                    .iter_mut()
                    .flat_map(|(_, _, items, _)| items.iter_mut()),
            )
            .chain(
                self.cars
                    .iter_mut()
                    .flatten()
                    .flat_map(|(_, items)| items.iter_mut()),
            )
        {
            instance.reset_animation();
        }
        for head in &mut self.signals {
            head.reset_animations();
        }
        self.reset_traffic_for_jump();
    }

    pub fn background(&self, eye: Pose) -> Vec<Draw<'_>> {
        background::draw(&self.background, eye)
    }
    pub fn interior_loaded(&self, source: usize) -> bool {
        self.interiors.contains_key(&source)
    }
    pub fn interior(
        &self,
        source: usize,
        ctx: &Inputs,
        base: Pose,
        previous: Pose,
        trace: Option<&mut Vec<CabGlyph>>,
    ) -> Result<Vec<Draw<'_>>> {
        if let Some(instances) = self.interiors.get(&source) {
            cab::draw(instances, ctx, base, previous, trace)
        } else {
            self.cab(ctx, base, previous, trace)
        }
    }
    pub fn has_animated_cab(&self) -> bool {
        !self.cab.is_empty()
    }
    pub fn cab(
        &self,
        ctx: &Inputs,
        base: Pose,
        previous: Pose,
        trace: Option<&mut Vec<CabGlyph>>,
    ) -> Result<Vec<Draw<'_>>> {
        cab::draw(&self.cab, ctx, base, previous, trace)
    }
    pub fn inputs<'a>(
        &'a self,
        view: &crate::scene::Viewpoint<'a>,
        train: &'a openbve_sim::Train,
        route: &Route,
    ) -> Inputs<'a> {
        let mut inputs = Inputs::new(view, train, route, &self.timetables);
        if view.timetable && !view.ui.paper {
            inputs.table_paths = inputs
                .overrides
                .map(|id| self.timetable_paths.get(&id?.0).map(PathBuf::as_path));
            inputs.embedded_table = self.cab.iter().any(|i| {
                i.model
                    .declaration
                    .as_ref()
                    .is_some_and(|d| d.texture_override == TextureOverride::Timetable)
            });
        }
        inputs
    }
    #[cfg(test)]
    pub fn scenery(&self, ctx: &Inputs) -> Result<Vec<Draw<'_>>> {
        Ok(self
            .scenery_in(ctx, None, ctx.position)?
            .into_iter()
            .filter(|draw| !matches!(draw.placement, Placement::Caster(_)))
            .collect())
    }
    pub fn scenery_in(
        &self,
        ctx: &Inputs,
        volume: Option<&openbve_render::lighting::RayVolume>,
        camera_position: f64,
    ) -> Result<Vec<Draw<'_>>> {
        let mut draws = Vec::with_capacity(self.draw_capacity.get());
        let distance = self.viewing.metres();
        for (z, pose, instances, [near, far]) in &self.scenery {
            // Both the outgoing and the incoming atlas contain this band.
            // Do not expose the extra geometry to the primary rasterizer.
            let gap = (*near - camera_position).max(camera_position - *far);
            let placement = if gap > distance + CASTER_MARGIN {
                continue;
            } else if gap >= distance && (z - camera_position).abs() > distance {
                Placement::Caster(*pose)
            } else {
                Placement::Fixed(*pose)
            };
            let mut host = ctx.at(*z, *pose);
            // Ordinary scenery has no assigned section. Only train and
            // signal instances use their corresponding live aspect.
            host.aspect = 0;
            for instance in instances {
                instance.append(&host, placement, &mut draws, volume)?;
            }
        }
        for signal in &self.signals {
            if (signal.z - camera_position).abs() <= distance {
                signal.append(ctx, volume, &mut draws)?;
            }
        }
        self.draw_capacity.set(draws.len().saturating_add(2048));
        Ok(draws)
    }
    pub fn car(
        &self,
        i: usize,
        current: Pose,
        previous: Pose,
        ctx: &Inputs,
    ) -> Result<Option<Vec<Draw<'_>>>> {
        let Some(Some((reversed, instances))) = self.cars.get(i) else {
            return Ok(None);
        };
        let mut local = *ctx;
        if *reversed {
            local.doors.swap(0, 1);
            local.reversed_body = true;
        }
        let face = |mut p: Pose| {
            if *reversed {
                p.orientation.side *= -1.;
                p.orientation.direction *= -1.;
            }
            p
        };
        let mut draws = Vec::new();
        for instance in instances {
            instance.append(
                &local,
                Placement::Moving {
                    current: face(current),
                    previous: face(previous),
                },
                &mut draws,
                None,
            )?;
        }
        Ok(Some(draws))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_xml_uncoupling_checks_the_joint_but_uses_the_retained_tail() -> Result<()> {
        use openbve_formats::train::CarIndex;
        use openbve_sim::{Controls, CouplerEnd, Driver, Train, World};
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("train.xml");
        std::fs::write(
            &file,
            "<openBVE><Train><Car/><Coupler><CanUncouple>true</CanUncouple><UncouplingBehaviour>ReleasedUncoupledConsist</UncouplingBehaviour></Coupler><Car/><Coupler><CanUncouple>false</CanUncouple></Coupler><Car/></Train></openBVE>",
        )?;
        let route = crate::demo_route()?;
        for (end, selected, emergency) in
            [(CouplerEnd::Front, 1, true), (CouplerEnd::Rear, 0, false)]
        {
            let mut dat = crate::demo_train()?;
            dat.car.motors = 1;
            dat.car.trailers = 2;
            let mut consist = dat.consist()?;
            consist.apply_train_xml(&file, dat.cab.car)?;
            let mut world = World::new(&route);
            let id = world.add(
                Train::with_consist(dat, consist, 180., 0.)?,
                Driver::Manual(Controls::default()),
            );
            world.uncouple(id, CarIndex(selected), end)?;
            let (_, brake) = world.detached(id).next().context("detached cars")?;
            assert_eq!(brake.emergency, emergency);
        }
        Ok(())
    }
    #[test]
    fn uncoupled_stock_keeps_original_models_without_the_player_plugin() -> Result<()> {
        use openbve_formats::train::{CarIndex, read_extensions_cfg};
        use openbve_sim::{Controls, CouplerEnd, Driver, Train, World};
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        let ext = root.join("extensions.cfg");
        std::fs::write(
            &ext,
            "[Car0]\nObject=head.animated\n[Car1]\nObject=tail.csv",
        )?;
        std::fs::write(
            root.join("head.animated"),
            "[Object]\nStates=idle.csv,active.csv\nStateFunction=if[playertrain | pluginstate[1],1,0]",
        )?;
        for (name, color) in [("idle", 40), ("active", 100), ("tail", 170)] {
            std::fs::write(
                root.join(format!("{name}.csv")),
                format!("CreateMeshBuilder\nCube,1,2,3\nSetColor,{color},0,0"),
            )?;
        }
        let mut dat = crate::demo_train()?;
        dat.car.motors = 1;
        dat.car.trailers = 1;
        let consist = read_extensions_cfg(&ext, None, &dat)?;
        let train = Train::with_consist(dat, consist.clone(), 180., 0.)?;
        let route = crate::demo_route()?;
        let mut world = World::new(&route);
        let id = world.add(train, Driver::Manual(Controls::default()));
        world.uncouple(id, CarIndex(1), CouplerEnd::Front)?;
        let (static_cars, controls) = world.detached(id).next().context("detached car")?;
        let player = world.train(id).context("player train")?;
        let pose = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        let ctx = Inputs {
            train: Some(player),
            panel: Some(&[0, 1]),
            cars: 1,
            ..Default::default()
        };
        let mut cache = PageCache::default();
        for _ in 0..2 {
            let mut assets = Assets::default();
            assets.reuse_sources(cache, 16 << 20);
            let _atlas = assets.begin_page(Some(&consist));
            cache = assets.finish_sources();
            let playback = assets.playback();
            for (group, host, red) in [
                (player, ctx, 170),
                (static_cars, ctx.detached(static_cars, controls), 40),
            ] {
                let source = group.cars()[0].source_index().0;
                let draws = playback
                    .car(source, pose, pose, &host)?
                    .context("car model")?;
                assert_eq!(draws.first().context("body draw")?.color[0], red);
            }
        }
        Ok(())
    }

    #[test]
    fn returning_to_a_car_refreshes_the_over_door_display_on_its_first_frame() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(path.join("extensions.cfg"), "[Car0]\nObject=body.animated")?;
        std::fs::write(
            path.join("body.animated"),
            "[Object]\nStates=station.csv,map.csv\nStateFunction=If[pluginstate[90] < 2,0,1]\nRefreshRate=1",
        )?;
        for (name, red) in [("station", 100), ("map", 200)] {
            std::fs::write(
                path.join(format!("{name}.csv")),
                format!("CreateMeshBuilder\nCube,1,1,1\nSetColor,{red},0,0"),
            )?;
        }
        let consist = openbve_formats::train::read_extensions_cfg(
            &path.join("extensions.cfg"),
            None,
            &crate::demo_train()?,
        )?;
        let mut assets = Assets::default();
        let _atlas = assets.begin_page(Some(&consist));
        let playback = assets.playback();
        let base = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        for (time, status, snapshot, red) in [
            (0., 1, true, 100),
            (0.1, 3, false, 100),
            (100., 3, true, 200),
        ] {
            let mut panel = [0; 256];
            panel[90] = status;
            let ctx = Inputs {
                time,
                snapshot,
                panel: Some(&panel),
                ..Default::default()
            };
            let parts = playback.car(0, base, base, &ctx)?.context("missing car")?;
            assert_eq!(parts.first().context("missing map")?.color[0], red);
        }
        Ok(())
    }

    #[test]
    fn sliding_car_door_retains_previous_local_motion_across_page_change() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(path.join("extensions.cfg"), "[Car0]\nObject=body.animated")?;
        std::fs::write(
            path.join("body.animated"),
            "[Object]\nStates=leaf.csv\nPosition=-1.6,2,3\nTranslateZFunction=leftdoors * -0.75",
        )?;
        std::fs::write(path.join("leaf.csv"), "CreateMeshBuilder\nCube,0.02,1,0.4")?;
        let consist = openbve_formats::train::read_extensions_cfg(
            &path.join("extensions.cfg"),
            None,
            &crate::demo_train()?,
        )?;
        let mut cache = PageCache::default();
        let mut prior = None;
        let at = |z| Pose {
            position: WorldPos64(DVec3::Z * z),
            orientation: Orientation64::IDENTITY,
        };
        let mut old_distance = 0.;
        for (frame, open) in [0., 0.5, 1., 1., 0.].into_iter().enumerate() {
            let mut assets = Assets::default();
            assets.reuse_sources(cache, 16 << 20);
            let _atlas = assets.begin_page(Some(&consist));
            cache = assets.finish_sources();
            let mut playback = assets.playback();
            if let Some(old) = &mut prior {
                playback.continue_cab(old);
            }
            let z = frame as f64;
            let ctx = Inputs {
                time: z * 0.1,
                doors: [open, 0.],
                ..Default::default()
            };
            let draws = playback
                .car(0, at(z), at(z - 1.), &ctx)?
                .context("missing door")?;
            let Placement::Moving { current, previous } = draws[0].placement else {
                anyhow::bail!("stationary door");
            };
            assert_eq!(current.position.0.z, z + 3. - open * 0.75);
            assert_eq!(previous.position.0.z, z - 1. + 3. - old_distance);
            old_distance = open * 0.75;
            prior = Some(playback);
        }
        Ok(())
    }

    #[test]
    fn cab_and_reversed_car_are_ready_together_across_pages() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(
            path.join("extensions.cfg"),
            "[Car0]\nObject=body.animated\nReversed=true",
        )?;
        std::fs::write(
            path.join("body.animated"),
            "[Object]\nStates=body.csv,missing.b3d\nPosition=0,0,2\n[Object]\nStates=missing.b3d",
        )?;
        std::fs::write(
            path.join("body.csv"),
            "CreateMeshBuilder\nCube,1,1,1\nLoadTexture,body.png",
        )?;
        std::fs::write(path.join("panel.animated"), "[Object]\nStates=cab.csv")?;
        std::fs::write(path.join("cab.csv"), "CreateMeshBuilder\nCube,1,1,1")?;
        image::save_buffer(
            path.join("body.png"),
            &[20u8, 30, 40],
            1,
            1,
            image::ColorType::Rgb8,
        )?;
        let consist = openbve_formats::train::read_extensions_cfg(
            &path.join("extensions.cfg"),
            None,
            &crate::demo_train()?,
        )?;
        let pose = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        let mut cache = PageCache::default();
        for page in 0..3 {
            let mut assets = Assets::default();
            assets.reuse_sources(cache, 16 << 20);
            let mut atlas = assets.begin_page(Some(&consist));
            assets.load_cab(&mut atlas, path, false)?;
            cache = assets.finish_sources();
            assert!(cache.exterior_atlas_indices().is_some());
            if page == 1 {
                // Replay an oversized exterior where only the atlas fits.
                cache.clear_exterior_images();
            }
            let images = assets.take_images();
            let playback = assets.playback();
            assert_eq!(playback.report.warnings.len(), 1);
            assert!(playback.report.warnings[0].contains("2 references"));
            let ctx = Inputs::default();
            let cab = playback.cab(&ctx, pose, pose, None)?;
            assert!(!cab.is_empty());
            let body = playback.car(0, pose, pose, &ctx)?.context("missing car")?;
            let part = body.first().context("missing car geometry")?;
            let image = part
                .material
                .and_then(|m| m.day)
                .context("missing car texture")?;
            assert_eq!(images[image.0].rgba, [20, 30, 40, 255]);
            let Placement::Moving { current, .. } = part.placement else {
                anyhow::bail!("static train exterior");
            };
            assert_eq!(current.position.0, DVec3::Z * -2.);
            assert!(part.meshlet.first_index < cab[0].meshlet.first_index);
        }
        Ok(())
    }

    #[test]
    fn session_cache_survives_cancellation_and_reuses_animated_and_static_assets() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(path.join("extensions.cfg"), "[Car0]\nObject=body.animated")?;
        std::fs::write(path.join("body.animated"), "[Object]\nStates=body.csv")?;
        std::fs::write(
            path.join("body.csv"),
            "CreateMeshBuilder\nCube,1,1,1\nLoadTexture,body.png",
        )?;
        std::fs::write(path.join("panel.animated"), "[Object]\nStates=cab.csv")?;
        std::fs::write(
            path.join("cab.csv"),
            "CreateMeshBuilder\nCube,1,1,1\nLoadTexture,cab.png",
        )?;
        std::fs::write(
            path.join("prop.csv"),
            "CreateMeshBuilder\nCube,1,1,1\nLoadTexture,prop.png",
        )?;
        for (name, rgb) in [
            ("body.png", [10u8, 20, 30]),
            ("cab.png", [40u8, 50, 60]),
            ("prop.png", [70u8, 80, 90]),
        ] {
            image::save_buffer(path.join(name), &rgb, 1, 1, image::ColorType::Rgb8)?;
        }
        let consist = openbve_formats::train::read_extensions_cfg(
            &path.join("extensions.cfg"),
            None,
            &crate::demo_train()?,
        )?;
        let cache = PageCache::default();
        {
            let mut assets = Assets::default();
            assets.reuse_sources(cache.clone(), 16 << 20);
            let mut atlas = assets.begin_page(Some(&consist));
            assets.load_cab(&mut atlas, path, false)?;
            assert!(assets.cache(&mut atlas, &path.join("prop.csv")));
            // Simulate cancelling an in-flight worker before finish_sources().
        }
        assert!(cache.exterior_atlas_indices().is_some());
        // Overwrite/remove source files on disk: the next load after reposition()
        // must still succeed completely from the shared session cache.
        std::fs::write(path.join("panel.animated"), "; empty on disk")?;
        for name in [
            "body.animated",
            "body.csv",
            "body.png",
            "cab.csv",
            "cab.png",
            "prop.csv",
            "prop.png",
        ] {
            std::fs::remove_file(path.join(name))?;
        }
        let mut next = Assets::default();
        next.reuse_sources(cache, 16 << 20);
        let mut atlas = next.begin_page(Some(&consist));
        next.load_cab(&mut atlas, path, false)?;
        assert!(next.cache(&mut atlas, &path.join("prop.csv")));
        let images = next.take_images();
        assert_eq!(images.len(), 3);
        assert_eq!(images[0].rgba, [10, 20, 30, 255]);
        assert_eq!(images[1].rgba, [40, 50, 60, 255]);
        assert_eq!(images[2].rgba, [70, 80, 90, 255]);
        Ok(())
    }

    #[test]
    fn legacy_consist_displays_textured_cars_alongside_cab() -> Result<()> {
        use openbve_formats::train::{read_extensions_cfg, read_train_dat};
        let Some(paths) = std::env::var_os("OPENBVE_EXTERIOR_TRAINS") else {
            return Ok(());
        };
        let pose = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        for path in std::env::split_paths(&paths) {
            let dat = read_train_dat(&path.join("train.dat"), None)?;
            let consist = read_extensions_cfg(&path.join("extensions.cfg"), None, &dat)?;
            let mut assets = Assets::default();
            assets.reuse_sources(PageCache::default(), 4096 << 20);
            let start = std::time::Instant::now();
            let mut atlas = assets.begin_page(Some(&consist));
            eprintln!(
                "Exterior in {:?}, {} MiB source, {} MiB cached",
                start.elapsed(),
                assets
                    .textures
                    .images
                    .iter()
                    .map(|i| i.rgba.len())
                    .sum::<usize>()
                    >> 20,
                assets.textures.cache.cached_bytes() >> 20
            );
            assets.load_cab(&mut atlas, &path, true)?;
            eprintln!(
                "Consist in {:?}, {} triangles, {} images",
                start.elapsed(),
                atlas.indices().len() / 3,
                assets.textures.images.len()
            );
            let playback = assets.playback();
            for i in 0..consist.cars.len() {
                let draws = playback
                    .car(i, pose, pose, &Inputs::default())?
                    .context("missing car")?;
                let textured = draws
                    .iter()
                    .filter(|d| d.material.is_some_and(|m| m.day.is_some()))
                    .count();
                eprintln!("car {i}: {} draws, {textured} textured", draws.len());
                assert!(textured > 0);
            }
            let cache = assets.finish_sources();
            let count = cache.exterior_atlas_indices().context("exterior atlas")?;
            drop(assets);
            let mut adjacent = Assets::default();
            adjacent.reuse_sources(cache, 4096 << 20);
            let start = std::time::Instant::now();
            let next = adjacent.begin_page(Some(&consist));
            eprintln!("Restored exterior in {:?}", start.elapsed());
            assert_eq!(count, next.indices().len());
        }
        Ok(())
    }
    #[test]
    fn installed_split_door_edges_meet_and_slide_apart_on_the_correct_side() -> Result<()> {
        let Some(folder) = std::env::var_os("OPENBVE_SP1900_TRAIN") else {
            return Ok(());
        };
        let folder = Path::new(&folder);
        let dat = openbve_formats::train::read_train_dat(&folder.join("train.dat"), None)?;
        let mut consist = openbve_formats::train::read_extensions_cfg(
            &folder.join("extensions.cfg"),
            None,
            &dat,
        )?;
        consist.cars.truncate(1);
        let mut assets = Assets::default();
        let _atlas = assets.begin_page(Some(&consist));
        let playback = assets.playback();
        let pose = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        let (_, instances) = playback.cars[0].as_ref().context("exterior")?;
        for (frame, doors) in [[0., 0.], [1., 0.], [0., 0.], [0., 1.], [0., 0.]]
            .into_iter()
            .enumerate()
        {
            let ctx = Inputs {
                time: frame as f64,
                doors,
                ..Default::default()
            };
            let mut gaps = [0.; 2];
            let mut leaves = 0;
            for instance in instances {
                let Some(name) = instance
                    .model
                    .declaration
                    .as_ref()
                    .and_then(|d| d.states.first())
                    .and_then(Option::as_deref)
                else {
                    continue;
                };
                let (side, upper) = match name.to_ascii_lowercase().as_str() {
                    "door\\doorl_l.b3d" => (0, false),
                    "door\\doorl_r.b3d" => (0, true),
                    "door\\doorr_l.b3d" => (1, true),
                    "door\\doorr_r.b3d" => (1, false),
                    _ => continue,
                };
                let mut draws = Vec::new();
                instance.append(
                    &ctx,
                    Placement::Moving {
                        current: pose,
                        previous: pose,
                    },
                    &mut draws,
                    None,
                )?;
                let part = draws.first().context("leaf")?;
                let Placement::Moving { current, .. } = part.placement else {
                    anyhow::bail!("fixed door");
                };
                assert!(
                    part.material
                        .is_some_and(|m| m.day.is_some() && m.cull_back_face)
                );
                let edge = current.position.0.z
                    + f64::from(if upper {
                        part.meshlet.min.z
                    } else {
                        part.meshlet.max.z
                    });
                gaps[side] += if upper { edge } else { -edge };
                leaves += 1;
            }
            eprintln!("doors {doors:?}: centre doorway gaps {gaps:?} m");
            assert_eq!(leaves, 4);
            for (gap, open) in gaps.into_iter().zip(doors) {
                assert!(if open == 0. {
                    gap.abs() < 0.001
                } else {
                    gap > 1.5
                });
            }
        }
        Ok(())
    }

    #[test]
    fn installed_route_destination_drives_over_door_map() -> Result<()> {
        use openbve_formats::train::{read_extensions_cfg, read_train_dat};
        use openbve_sim::{Controls, Driver, Train, World};
        let (Some(route), Some(folder), Some(position), Some(destination)) = (
            std::env::var_os("OPENBVE_DRM_ROUTE"),
            std::env::var_os("OPENBVE_DRM_TRAIN"),
            std::env::var_os("OPENBVE_DRM_POSITION"),
            std::env::var_os("OPENBVE_DRM_DESTINATION"),
        ) else {
            return Ok(());
        };
        let route = openbve_formats::route::read_route(Path::new(&route), None, 1)?;
        let folder = Path::new(&folder);
        let dat = read_train_dat(&folder.join("train.dat"), None)?;
        let mut consist = read_extensions_cfg(&folder.join("extensions.cfg"), None, &dat)?;
        let position = position.to_string_lossy().parse::<f64>()?;
        let train = Train::with_consist(dat, consist.clone(), position, 0.)?;
        let mut world = World::new(&route);
        let controls = Controls::default();
        let id = world.add(train, Driver::Manual(controls));
        eprintln!(
            "Map at {position} m, destination {:?}",
            world.destination(id)
        );
        assert_eq!(
            world.destination(id),
            Some(destination.to_string_lossy().parse()?)
        );
        let train = world.train(id).context("train")?;
        consist.cars.truncate(1);
        let mut assets = Assets::default();
        let _atlas = assets.begin_page(Some(&consist));
        let playback = assets.playback();
        let mut safety = crate::safety::Safety::load(folder, train.specification())?;
        safety.update(&route, id, train, world.signals(), controls, world.time())?;
        let pose = Pose {
            position: WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        let view = crate::scene::Viewpoint {
            ui: &crate::overlay::State::default(),
            automatic: false,
            zoom: 1.,
            panel: Some(&safety.panel),
            controls,
            world: &world,
            id,
            eye: pose,
            mode: crate::Camera::Exterior,
            track_anchor: None,
            alpha: 1.,
            timetable: false,
            wiper_speed: 0,
            cab_car: 0,
            panel_transform: [0., 0., 1.],
        };
        let ctx = playback
            .inputs(&view, train, &route)
            .car(&route, position, pose);
        let draws = playback.car(0, pose, pose, &ctx)?.context("car")?;
        let mut maps = Vec::new();
        for (key, image) in &assets.textures.ids {
            let Some(image) = image else { continue };
            let path = key.path.replace('\\', "/").to_ascii_lowercase();
            if path.contains("/drm/")
                && draws
                    .iter()
                    .any(|d| d.material.is_some_and(|m| m.day == Some(*image)))
            {
                let pixels = &assets.textures.images[image.0].rgba;
                if pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|px| px[3] > 0 && px[..3].iter().any(|&v| v > 127))
                {
                    maps.push(path.rsplit('/').next().unwrap_or_default().to_owned());
                }
            }
        }
        eprintln!(
            "{} panel[90]={:?} panel[22]={:?} visible map textures {maps:?}",
            safety.name(),
            safety.panel.get(90),
            safety.panel.get(22)
        );
        safety.unload()?;
        assert!(!maps.is_empty());
        Ok(())
    }

    #[test]
    fn texture_shifts_and_timetable_follow_each_instance() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        let csv = "CreateMeshBuilder\nCube,1,1,1\nLoadTexture,wall.png\nSetDecalTransparentColor,255,0,255";
        std::fs::write(base.join("wall.csv"), csv)?;
        for (name, rgb) in [
            ("wall.png", [255u8, 0, 255]),
            ("day.png", [1, 2, 3]),
            ("night.png", [4, 5, 6]),
        ] {
            image::save_buffer(base.join(name), &rgb, 1, 1, image::ColorType::Rgb8)?;
        }
        std::fs::write(
            base.join("board.animated"),
            "[Object]\nStates=wall.csv,wall.csv\nTextureShiftXFunction=time * 0.5\nTextureShiftYFunction=-0.25\nTextureOverride=Timetable",
        )?;
        let path = base.join("route.csv");
        let mut r = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) board.animated\nWith Track\n0,.Pitch 0\n30,.FreeObj 0;1\n100,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        let mut atlas = MeshAtlas::default();
        assets.load_route(&mut atlas, &r, &path, 0.)?;
        // Repeating a state should share the mesh while retaining both script slots.
        assert_eq!(assets.textures.prototypes.len(), 1);
        r.settings.timetable_day.insert(0, "day.png".into());
        r.settings.timetable_night.insert(0, "night.png".into());
        assets.load_timetables(&r, Some(base))?;
        let playback = assets.playback();
        let mut ctx = Inputs {
            time: 1.,
            ..Default::default()
        };
        let state = playback
            .scenery(&ctx)?
            .first()
            .and_then(|d| d.material)
            .context("material")?;
        assert_eq!(state.texture_shift, [0.5, 0.75]);
        assert_eq!(state.wrap, [true, true]);
        assert_eq!(state.day, Some(ImageId(0)));
        assert_eq!(assets.textures.images.len(), 3);
        assert_eq!(assets.textures.images[0].rgba[3], 0);
        ctx.time = 1.5;
        ctx.timetable = true;
        ctx.overrides = playback.timetables[&0];
        assert_eq!(ctx.overrides, [Some(ImageId(1)), Some(ImageId(2))]);
        let state = playback
            .scenery(&ctx)?
            .first()
            .and_then(|d| d.material)
            .context("timetable")?;
        assert_eq!(state.texture_shift, [0.75, 0.75]);
        assert_eq!([state.day, state.night], ctx.overrides);
        Ok(())
    }

    #[test]
    fn route_block_models_follow_rail_chords_and_ground_height() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        std::fs::write(base.join("box.csv"), "CreateMeshBuilder\nCube,1,1,1")?;
        let path = base.join("route.csv");
        let r = openbve_formats::route::parse_route(
            &path,
            "With Structure\n.Rail(0) box.csv\n.Ground(0) box.csv\n.WallL(1) box.csv\n.FreeObj(1) box.csv\nWith Track\n0,.Height 4,.RailStart 1;5;1;0,.Wall 1;-1;1\n10,.FreeObj 1;1;2;3\n25,.Rail 1;5;1;0\n850,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::with_viewing(ViewingDistance::new(220));
        assets.load_route(&mut MeshAtlas::default(), &r, &path, 0.)?;
        let positions = assets
            .scenery
            .iter()
            .map(|(_, p, _)| p.position.0)
            .collect::<Vec<_>>();
        assert!(positions.contains(&DVec3::ZERO));
        assert!(positions.contains(&DVec3::new(0., -4., 0.)));
        assert_eq!(
            positions
                .iter()
                .filter(|&&v| v == DVec3::new(5., 1., 0.))
                .count(),
            2
        );
        assert!(positions.contains(&DVec3::new(7., 4., 10.)));
        // Include the furthest block when standing at the end of the
        // overlap, without instantiating the rest of the route.
        assert!(positions.iter().any(|v| v.z == 575.));
        assert!(positions.iter().any(|v| v.z == 725.));
        assert!(
            positions
                .iter()
                .all(|v| v.z <= 220. + page_reserve(220.) + CASTER_MARGIN + 16.)
        );
        Ok(())
    }

    #[test]
    fn reference_lighting_saturates_the_brighter_rgb_sum() {
        use openbve_formats::route::Lighting;
        let mut light = Lighting {
            ambient: Some([80; 3]),
            directional: Some([32; 3]),
            ..Default::default()
        };
        assert_eq!(darkness(light), 0.5);
        light.directional = Some([161; 3]);
        assert_eq!(darkness(light), 0.);
    }

    #[test]
    fn residency_uses_placement_and_stops_even_for_anonymous_materials() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for i in 1..=3 {
            image::save_buffer(
                dir.path().join(format!("{i}.png")),
                &[0, 120, 240],
                1,
                1,
                image::ColorType::Rgb8,
            )?;
            std::fs::write(
                dir.path().join(format!("{i}.csv")),
                format!("CreateMeshBuilder\nCube,1,1,1\nLoadTexture,{i}.png"),
            )?;
        }
        let path = dir.path().join("route.csv");
        let r = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) 1.csv\nStructure.FreeObj(2) 2.csv\nStructure.FreeObj(3) 3.csv\nWith Track\n0,.Pitch 0\n30,.FreeObj 0;1\n700,.Sta XYZ,.FreeObj 0;2\n1600,.FreeObj 0;3\n2000,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::with_viewing(ViewingDistance::new(1600));
        assets.load_route(&mut MeshAtlas::default(), &r, &path, 0.)?;
        let detail = assets.detail_images(&r, 0.);
        assert_eq!(assets.textures.images.len(), 3);
        for (key, id) in &assets.textures.ids {
            assert_eq!(
                detail.contains(&id.context("missing image")?),
                !key.path.ends_with("3.png")
            );
        }
        Ok(())
    }

    #[test]
    fn block_relative_free_object_uses_material_and_angle() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("post.csv"),
            "CreateMeshBuilder\nCube,1,2,1\nSetColor,10,20,30",
        )?;
        let path = dir.path().join("route.csv");
        let r = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) post.csv\nWith Track\n0,.Pitch 0\n30,.FreeObj 0;1;2;3;90\n100,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &r, &path, 0.)?;
        let playback = assets.playback();
        let draws = playback.scenery(&Inputs::default())?;
        let draw = draws.first().context("missing post")?;
        assert_eq!(draw.color, [10, 20, 30, 255]);
        let Placement::Fixed(p) = draw.placement else {
            anyhow::bail!("post must be static")
        };
        assert_eq!(p.position.0, DVec3::new(2., 3., 30.));
        assert!(p.orientation.direction.distance(DVec3::X) < 1e-8);
        assert!(
            playback
                .scenery(&Inputs {
                    position: 631.,
                    ..Default::default()
                })?
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn late_page_preserves_two_kilometres_at_the_hold_boundary() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("post.csv"), "CreateMeshBuilder\nCube,1,2,1")?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) post.csv\nWith Track\n0,.Pitch 0\n3250,.FreeObj 0;1\n3275,.FreeObj 0;1\n3425,.FreeObj 0;1\n3500,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::with_viewing(ViewingDistance::new(2000));
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        // 3275 is resident as a caster at the hold boundary, 3425 is outside.
        assert_eq!(assets.scenery.len(), 2);
        let playback = assets.playback();
        assert!(playback.scenery(&Inputs::default())?.is_empty());
        let draws = playback.scenery_in(&Inputs::default(), None, 1250.)?;
        assert_eq!(draws.len(), 2);
        assert!(matches!(draws[1].placement, Placement::Caster(_)));
        assert_eq!(
            playback
                .scenery(&Inputs {
                    position: 1250.,
                    ..Default::default()
                })?
                .len(),
            1
        );
        Ok(())
    }

    #[test]
    fn bridge_enters_view_by_geometry_before_the_placement_origin() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("bridge.csv"),
            "CreateMeshBuilder
Cube,120,2,1",
        )?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) bridge.csv
With Track
0,.Pitch 0
700,.FreeObj 0;1;0;0;90
900,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        let playback = assets.playback();
        assert!(!playback.scenery(&Inputs::default())?.is_empty());
        assert!(
            playback
                .scenery(&Inputs {
                    position: -22.,
                    ..Default::default()
                })?
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn adjacent_pages_hold_an_addface2_caster_outside_primary_range() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("deck.csv"),
            "CreateMeshBuilder\nAddVertex,-10,6,0\nAddVertex,10,6,0\nAddVertex,10,6,4\nAddFace2,0,1,2",
        )?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) deck.csv\nWith Track\n0,.Pitch 0\n1295,.FreeObj 0;1\n1500,.Pitch 0",
            1,
        )?;
        let host = Inputs::default();
        let mut poses = Vec::new();
        for center in [0., 975.] {
            let mut assets = Assets::default();
            assets.load_route(&mut MeshAtlas::default(), &route, &path, center)?;
            let page = assets.playback();
            let draws = page.scenery_in(&host, None, 550.)?;
            assert_eq!(draws.len(), 1);
            let Placement::Caster(pose) = draws[0].placement else {
                anyhow::bail!("deck entered the primary pass")
            };
            assert!(!draws[0].material.context("deck material")?.cull_back_face);
            poses.push(pose.position);
            assert!(matches!(
                page.scenery_in(&host, None, 700.)?[0].placement,
                Placement::Fixed(_)
            ));
        }
        assert_eq!(poses[0], poses[1]);
        Ok(())
    }

    #[test]
    fn viewing_distance_controls_both_resident_and_visible_objects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("post.csv"), "CreateMeshBuilder\nCube,1,2,1")?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) post.csv\nWith Track\n0,.Pitch 0\n400,.FreeObj 0;1\n700,.FreeObj 0;1\n750,.FreeObj 0;1\n900,.Pitch 0",
            1,
        )?;
        for (metres, loaded, visible) in [(200, 2, 0), (600, 3, 1), (800, 3, 3)] {
            let mut assets = Assets::with_viewing(ViewingDistance::new(metres));
            assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
            assert_eq!(assets.scenery.len(), loaded);
            assert_eq!(
                assets.playback().scenery(&Inputs::default())?.len(),
                visible
            );
        }
        Ok(())
    }

    #[test]
    fn pinned_scenery_keeps_animated_displays_without_pinning_animated_trains() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let write_png = |name: &str, w: u32, h: u32| -> Result<()> {
            image::save_buffer(
                dir.path().join(name),
                &vec![180u8; (w * h * 3) as usize],
                w,
                h,
                image::ColorType::Rgb8,
            )?;
            Ok(())
        };
        write_png("pids_a.png", 64, 32)?;
        write_png("pids_b.png", 64, 32)?;
        write_png("clock.png", 16, 160)?;
        write_png("lrt_body.png", 128, 128)?;
        write_png("psd_door.png", 128, 64)?;
        write_png("huge_scroll.png", 2048, 2048)?;
        for (mesh, tex) in [
            ("pids_a.csv", "pids_a.png"),
            ("pids_b.csv", "pids_b.png"),
            ("clock.csv", "clock.png"),
            ("lrt_body.csv", "lrt_body.png"),
            ("psd_door.csv", "psd_door.png"),
            ("huge_scroll.csv", "huge_scroll.png"),
        ] {
            std::fs::write(
                dir.path().join(mesh),
                format!("CreateMeshBuilder\nCube,1,1,1\nLoadTexture,{tex}"),
            )?;
        }
        std::fs::write(
            dir.path().join("pids.animated"),
            "[Object]\nStates = pids_a.csv, pids_b.csv\nStateFunction = mod[time, 2]\n\
             [Object]\nStates = clock.csv\nTextureShiftYFunction = 0.1 * floor[time]\n",
        )?;
        std::fs::write(
            dir.path().join("lrt.animated"),
            "[Object]\nStates = lrt_body.csv\nRotateYFunction = 3.14159\n\
             [Object]\nStates = psd_door.csv\nTranslateXFunction = leftdoors\n\
             [Object]\nStates = huge_scroll.csv\nTextureShiftYFunction = time\n",
        )?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) pids.animated\nStructure.FreeObj(2) lrt.animated\n\
             With Track\n0,.Pitch 0\n20,.FreeObj 0;1\n25,.FreeObj 0;2\n200,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        let pinned = assets.pinned_images(0.);
        let id_of = |suffix: &str| -> Result<ImageId> {
            assets
                .textures
                .ids
                .iter()
                .find_map(|(k, v)| k.path.ends_with(suffix).then_some(*v).flatten())
                .with_context(|| format!("missing texture {suffix}"))
        };
        assert!(pinned.contains(&id_of("pids_a.png")?));
        assert!(pinned.contains(&id_of("pids_b.png")?));
        assert!(pinned.contains(&id_of("clock.png")?));
        assert!(!pinned.contains(&id_of("lrt_body.png")?));
        assert!(!pinned.contains(&id_of("psd_door.png")?));
        assert!(!pinned.contains(&id_of("huge_scroll.png")?));
        Ok(())
    }

    #[test]
    fn active_station_window_keeps_drm_sharp_across_long_viewing_pages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "With Track\n\
             47675,.Sta CKT\n\
             48650,.Sta STW\n\
             49750,.Sta CIO\n\
             50500,.Sta SHM\n\
             53451,.Sta TSH\n\
             54000,.Pitch 0",
            1,
        )?;
        // At viewing=2000m (travel_margin=750m), a page centered at 50504.9 m
        // activates right as the train stops at CIO (49750 m). CIO must stay
        // in the active DRM station window alongside SHM and TSH.
        let travel = travel_margin(2000.);
        let at_cio_handover = active_station_names(&route, 50504.9, travel);
        assert!(at_cio_handover.contains(&"cio".to_owned()));
        assert!(at_cio_handover.contains(&"shm".to_owned()));
        assert!(at_cio_handover.contains(&"tsh".to_owned()));
        // Approaching CIO from STW on page 48629.9 m must already keep CIO sharp.
        let before_cio = active_station_names(&route, 48629.9, travel);
        assert!(before_cio.contains(&"stw".to_owned()));
        assert!(before_cio.contains(&"cio".to_owned()));
        Ok(())
    }
}
