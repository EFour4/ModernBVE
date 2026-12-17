use anyhow::{Context, Result};
use glam::DVec3;
use openbve_formats::{
    Material, RawImageRgba8, StaticMesh32,
    animated::{AnimationFrame, AnimationInstance, ObjectBlock, TextureOverride, load_animated},
    mesh::read_mesh,
    route::{Object, RailId, Route},
    texture::TextureSlot,
    train::Consist,
    vfs::AssetVfs,
};
use openbve_math::{BlockIndex, Orientation64, Radians64, WorldPos64};
use openbve_render::{
    Draw, ImageId, MaterialState, Placement, Pose, Surface,
    geometry::{MeshAtlas, Meshlet},
};
mod background;
mod cab;
mod instruments;
pub use instruments::Instruments;
mod environment;
mod placements;
pub const PAGE_MARGIN: f64 = 250.;

pub fn page_reserve(viewing: f64) -> f64 {
    PAGE_MARGIN + viewing * 0.5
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
    sync::Arc,
};

#[derive(Default)]
pub struct Assets {
    viewing: ViewingDistance,
    background: Vec<Part>,
    cab: Vec<Instance>,
    models: HashMap<PathBuf, Vec<Arc<Model>>>,
    textures: Textures,
    timetables: HashMap<i32, [Option<ImageId>; 2]>,
    timetable_paths: HashMap<usize, PathBuf>,
    objects: Option<AssetVfs>,
    scenery: Vec<(f64, Pose, PathBuf)>,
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
    report: LoadReport,
    images: Vec<RawImageRgba8>,
    ids: HashMap<TextureKey, Option<ImageId>>,
    previous: PageCache,
    current: PageCache,
    prototypes: HashMap<(PathBuf, [bool; 2]), Vec<Part>>,
}

/// Decoded sources for the immediately adjacent page. Never shared between
/// routes, and never retains page-local image IDs, GPU handles or animation.
#[derive(Default)]
pub(super) struct PageCache {
    meshes: HashMap<PathBuf, StaticMesh32>,
    images: HashMap<TextureKey, RawImageRgba8>,
    bytes: usize,
    limit: usize,
}

#[derive(Hash, Eq, PartialEq, Clone)]
struct TextureKey {
    path: String,
    mask: Option<String>,
    key: Option<[u8; 3]>,
}

impl Textures {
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
        let loaded = match self.previous.images.remove(&key) {
            Some(image) => Ok(Some(image)),
            None => material.load_texture(slot),
        };
        let id = match loaded {
            Ok(Some(image)) => {
                let bytes = image.rgba.len();
                if bytes <= self.current.limit.saturating_sub(self.current.bytes) {
                    self.current.bytes += bytes;
                    self.current.images.insert(key.clone(), image.clone());
                }
                let id = ImageId(self.images.len());
                self.images.push(image);
                Some(id)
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

    fn parts(
        &mut self,
        atlas: &mut MeshAtlas,
        mesh: &StaticMesh32,
        repeat: [bool; 2],
    ) -> Result<Vec<Part>> {
        let mut parts = Vec::new();
        // An authored empty prototype (e.g. null.csv) hides just this state.
        if mesh.indices.is_empty() {
            return Ok(parts);
        }
        let batches = atlas.insert_full_detail(mesh)?;
        // OpenBveApi/Objects/Mesh.cs:89-126 checks every referenced UV.
        let mut inferred = [false; 2];
        for v in mesh
            .indices
            .iter()
            .filter_map(|&i| mesh.vertices.get(i as usize))
        {
            inferred[0] |= !(0.0..=1.0).contains(&v.uv.x);
            inferred[1] |= !(0.0..=1.0).contains(&v.uv.y);
        }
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
            material.cull_back_face = !batch.double_sided;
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

    fn load(&mut self, atlas: &mut MeshAtlas, path: &Path) -> Result<Vec<Model>> {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("animated"))
        {
            let mesh = match self.previous.meshes.remove(path) {
                Some(mesh) => mesh,
                None => read_mesh(path)?,
            };
            let parts = self.parts(atlas, &mesh, [false; 2])?;
            let bytes = std::mem::size_of_val(mesh.vertices.as_slice())
                + std::mem::size_of_val(mesh.indices.as_slice())
                + std::mem::size_of_val(mesh.batches.as_slice());
            if bytes <= self.current.limit.saturating_sub(self.current.bytes) {
                self.current.bytes += bytes;
                self.current.meshes.insert(path.to_owned(), mesh);
            }
            return Ok(vec![Model {
                declaration: None,
                states: vec![parts],
            }]);
        }
        let collection = load_animated(path, None)?;

        for warning in collection.warnings {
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
            .into_iter()
            .chain(collection.sounds.into_iter().filter_map(|s| s.object));
        let mut models = Vec::new();
        for object in objects {
            let repeat = object.declaration.texture_repeat();
            let mut states = Vec::new();
            for (slot, source) in object.states.into_iter().zip(object.sources) {
                let Some(mesh) = slot else {
                    states.push(Vec::new());
                    continue;
                };
                let key = (source.context("missing animated state source")?, repeat);
                if let Some(parts) = self.prototypes.get(&key) {
                    states.push(parts.clone());
                } else {
                    let parts = self.parts(atlas, &mesh, repeat)?;
                    self.prototypes.insert(key, parts.clone());
                    states.push(parts);
                }
            }
            models.push(Model {
                declaration: Some(object.declaration),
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
    pub(super) fn reuse_sources(&mut self, previous: PageCache, budget: u64) {
        self.textures.previous = previous;
        self.textures.current.limit = (budget / 8).min(512 << 20) as usize;
    }

    pub(super) fn finish_sources(&mut self) -> PageCache {
        self.textures.previous = PageCache::default();
        std::mem::take(&mut self.textures.current)
    }
    pub fn with_viewing(viewing: ViewingDistance) -> Self {
        Self {
            viewing,
            ..Default::default()
        }
    }
    fn cache(&mut self, atlas: &mut MeshAtlas, path: &Path) -> bool {
        !self
            .models
            .entry(path.to_owned())
            .or_insert_with(|| match self.textures.load(atlas, path) {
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
    }
    pub fn load_cab(&mut self, atlas: &mut MeshAtlas, path: &Path, live_panel: bool) -> Result<()> {
        self.cab = cab::load(&mut self.textures, atlas, path, live_panel)?;
        Ok(())
    }
    pub fn load_cars(&mut self, atlas: &mut MeshAtlas, consist: &Consist) {
        for car in &consist.cars {
            let body = car
                .body
                .object
                .as_ref()
                .filter(|path| self.cache(atlas, path))
                .map(|path| (path.clone(), car.body.reversed));
            self.cars.push(body);
        }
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
        self.background =
            background::load(&mut self.textures, atlas, r, &vfs, center, self.viewing)?;
        self.objects = Some(vfs);
        self.scenery.sort_by(|a, b| a.0.total_cmp(&b.0));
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
    pub fn pinned_images(&self) -> Vec<ImageId> {
        // Walk every cab state, including those currently invisible. An ATS
        // panel change must not require a new upload to display a sharp sign.
        let mut pinned: Vec<_> = self
            .cab
            .iter()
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
        pinned.sort_unstable_by_key(|id| id.0);
        pinned.dedup();
        pinned
    }
    pub fn prewarm_keys(&self) -> Vec<openbve_render::lighting::BlasKey> {
        let mut seen = std::collections::HashSet::new();
        self.models
            .values()
            .flatten()
            .flat_map(|model| model.states.iter().flatten())
            .filter(|part| part.color[3] == 255 && seen.insert(part.meshlet.first_index))
            .map(|part| openbve_render::lighting::BlasKey::new(&part.meshlet, Some(part.material)))
            .collect()
    }
    pub fn playback(&mut self) -> Playback {
        let instances = |path: &Path, z: f64| {
            self.models
                .get(path)
                .into_iter()
                .flatten()
                .map(|model| Instance {
                    model: Arc::clone(model),
                    animation: model.declaration.as_deref().map(|d| {
                        RefCell::new(Playing {
                            instance: d.clone().into_instance_at(openbve_math::TrackDistance(z)),
                            frame: None,
                            last_time: None,
                        })
                    }),
                })
                .collect::<Vec<_>>()
        };
        Playback {
            draw_capacity: Default::default(),
            viewing: self.viewing,
            report: std::mem::take(&mut self.textures.report),
            cab: std::mem::take(&mut self.cab),
            background: std::mem::take(&mut self.background),
            scenery: self
                .scenery
                .iter()
                .map(|(z, p, path)| (*z, *p, instances(path, *z)))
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
    fn append<'a>(
        &'a self,
        ctx: &Inputs,
        placement: Placement,
        out: &mut Vec<Draw<'a>>,
        volume: Option<&openbve_render::lighting::RayVolume>,
    ) -> Result<()> {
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
        let translate = |mut p: Pose| {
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
            Placement::Fixed(p) => Placement::Fixed(translate(p)),
            Placement::Moving { current, previous } => Placement::Moving {
                current: translate(current),
                previous: translate(previous),
            },
            other => other,
        };
        let visible = match (volume, placement) {
            (Some(volume), Placement::Fixed(pose)) => Some(volume.for_model(pose)),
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
    draw_capacity: std::cell::Cell<usize>,
    viewing: ViewingDistance,
    pub report: LoadReport,
    timetable_paths: HashMap<usize, PathBuf>,
    background: Vec<Part>,
    cab: Vec<Instance>,
    scenery: Vec<(f64, Pose, Vec<Instance>)>,
    cars: Vec<Option<(bool, Vec<Instance>)>>,
    timetables: HashMap<i32, [Option<ImageId>; 2]>,
}
impl Playback {
    /// A scenery page boundary is not a cab change. Keep the animation
    /// clocks, previous script values and damping while using the new
    /// page's geometry and texture IDs.
    pub fn continue_cab(&mut self, previous: &mut Self) {
        for (new, old) in self.cab.iter_mut().zip(&mut previous.cab) {
            if new.model.declaration == old.model.declaration {
                std::mem::swap(&mut new.animation, &mut old.animation);
            }
        }
    }

    pub fn background(&self, eye: Pose) -> Vec<Draw<'_>> {
        background::draw(&self.background, eye)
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
        self.scenery_in(ctx, None)
    }
    pub fn scenery_in(
        &self,
        ctx: &Inputs,
        volume: Option<&openbve_render::lighting::RayVolume>,
    ) -> Result<Vec<Draw<'_>>> {
        let mut draws = Vec::with_capacity(self.draw_capacity.get());
        let distance = self.viewing.metres();
        let start = self
            .scenery
            .partition_point(|s| s.0 < ctx.position - distance);
        for (z, pose, instances) in self
            .scenery
            .iter()
            .skip(start)
            .take_while(|s| s.0 <= ctx.position + distance)
        {
            for instance in instances {
                instance.append(
                    &ctx.at(*z, *pose),
                    Placement::Fixed(*pose),
                    &mut draws,
                    volume,
                )?;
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
                ctx,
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
            "With Structure\n.Rail(0) box.csv\n.Ground(0) box.csv\n.WallL(1) box.csv\n.FreeObj(1) box.csv\nWith Track\n0,.Height 4,.RailStart 1;5;1;0,.Wall 1;-1;1\n10,.FreeObj 1;1;2;3\n25,.Rail 1;5;1;0\n600,.Pitch 0",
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
        assert!(
            positions
                .iter()
                .all(|v| v.z <= 220. + page_reserve(220.) + 16.)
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
            "Structure.FreeObj(1) post.csv\nWith Track\n0,.Pitch 0\n3250,.FreeObj 0;1\n3275,.FreeObj 0;1\n3500,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::with_viewing(ViewingDistance::new(2000));
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        assert_eq!(assets.scenery.len(), 1);
        let playback = assets.playback();
        assert!(playback.scenery(&Inputs::default())?.is_empty());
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
    fn viewing_distance_controls_both_resident_and_visible_objects() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("post.csv"), "CreateMeshBuilder\nCube,1,2,1")?;
        let path = dir.path().join("route.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "Structure.FreeObj(1) post.csv\nWith Track\n0,.Pitch 0\n400,.FreeObj 0;1\n700,.FreeObj 0;1\n900,.Pitch 0",
            1,
        )?;
        for (metres, loaded, visible) in [(200, 1, 0), (600, 2, 1), (800, 2, 2)] {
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
}
