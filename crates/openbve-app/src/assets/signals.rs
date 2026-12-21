//! CsvRwRouteParser/Structures/Signals/Signal.cs. A head can refer to a
//! distant section. Track.Section itself does not place any geometry.
use super::*;
use openbve_formats::{
    BlendMode, GlowAttenuation,
    route::{CompatibilitySignals, SignalModel, read_compatibility_signals},
};
use std::collections::BTreeMap;

pub(super) struct Request {
    pub z: f64,
    pub pose: Pose,
    pub section: i32,
    pub model: i32,
    pub compatibility: bool,
    pub post: Option<Pose>,
}

type States<T> = Vec<(i32, Vec<T>)>;
pub(super) struct SignalHead<T> {
    pub z: f64,
    pose: Pose,
    section: i32,
    states: States<T>,
}

impl SignalHead<Arc<Model>> {
    pub(super) fn models(&self) -> impl Iterator<Item = &Arc<Model>> {
        self.states.iter().flat_map(|(_, models)| models)
    }
    pub(super) fn playback(&self) -> SignalHead<Instance> {
        SignalHead {
            z: self.z,
            pose: self.pose,
            section: self.section,
            states: self
                .states
                .iter()
                .map(|(aspect, objects)| {
                    (
                        *aspect,
                        objects
                            .iter()
                            .map(|model| Instance::new(model, self.z))
                            .collect(),
                    )
                })
                .collect(),
        }
    }
}

impl SignalHead<Instance> {
    pub(super) fn reset_animations(&mut self) {
        for (_, objects) in &mut self.states {
            for object in objects {
                object.reset_animation();
            }
        }
    }
    pub(super) fn append<'a>(
        &'a self,
        ctx: &Inputs,
        volume: Option<&openbve_render::lighting::RayVolume>,
        draws: &mut Vec<Draw<'a>>,
    ) -> Result<()> {
        let mut host = ctx.at(self.z, self.pose);
        // FunctionScripts.cs SectionAspectNumber uses the actual aspect
        // number, including the player's own occupancy, unlike plugin data.
        host.aspect = match usize::try_from(self.section) {
            Ok(0) => ctx.initial_aspect,
            Ok(section) => ctx
                .signals
                .get(section - 1)
                .map_or(0, |signal| signal.aspect),
            Err(_) => 0,
        };
        // SignalObject.Compatability.cs and SignalData.BVE4.cs use <=
        // comparisons and fall through to the final state.
        if let Some((_, objects)) = self
            .states
            .iter()
            .find(|(number, _)| host.aspect <= *number)
            .or_else(|| self.states.last())
        {
            for object in objects {
                object.append(&host, Placement::Fixed(self.pose), draws, volume)?;
            }
        }
        Ok(())
    }
}

struct Compatibility {
    vfs: AssetVfs,
    set: CompatibilitySignals,
}
impl Compatibility {
    fn load(name: &str) -> Result<Self> {
        let root = crate::ui::asset().join("Compatibility/Signals");
        Ok(Self {
            vfs: AssetVfs::new(&root)?,
            set: read_compatibility_signals(
                &crate::ui::signal_sets()
                    .iter()
                    .find(|(title, _)| title == name)
                    .map_or_else(|| root.join("Japanese.xml"), |(_, path)| path.clone()),
            )?,
        })
    }

    fn load_head(
        &self,
        assets: &mut Assets,
        atlas: &mut MeshAtlas,
        id: i32,
    ) -> Result<States<Arc<Model>>> {
        let head = usize::try_from(id)
            .ok()
            .and_then(|i| self.set.heads.get(i))
            .with_context(|| format!("unknown compatibility signal {id}"))?;
        let mut states = Vec::new();
        for (number, file) in head {
            let objects = if file.eq_ignore_ascii_case("null") {
                Vec::new()
            } else {
                let path = self.vfs.file(Path::new("."), file)?.0;
                assets.cache(atlas, &path);
                assets.models.get(&path).cloned().unwrap_or_default()
            };
            states.push((*number, objects));
        }
        Ok(states)
    }
}

pub(super) fn place(
    assets: &mut Assets,
    atlas: &mut MeshAtlas,
    route: &Route,
    vfs: &AssetVfs,
    requests: Vec<Request>,
) {
    let mut heads = HashMap::new();
    let compatibility = std::cell::OnceCell::new();
    for request in requests {
        let builtins = || {
            compatibility
                .get_or_init(|| {
                    Compatibility::load(&route.settings.compatibility_signals)
                        .map_err(|e| format!("Compatibility signals: {e}"))
                })
                .as_ref()
                .map_err(|msg| anyhow::anyhow!("{msg}"))
        };
        let key = (request.compatibility, request.model);
        let states = heads.entry(key).or_insert_with(|| {
            if !request.compatibility
                && let Some(model) = route.settings.signals.get(&request.model)
            {
                match custom(assets, atlas, vfs, model) {
                    Ok(states) => return states,
                    Err(error) => assets.textures.report.failed(&model.file, error.as_ref()),
                }
            }
            match builtins().and_then(|set| set.load_head(assets, atlas, request.model)) {
                Ok(states) => states,
                Err(error) => {
                    assets.textures.report.errors.push(error.to_string());
                    Vec::new()
                }
            }
        });
        if states.is_empty() {
            continue;
        }
        if let Some(pose) = request.post {
            match builtins().and_then(|set| Ok(set.vfs.file(Path::new("."), &set.set.post)?.0)) {
                Ok(path) => {
                    if assets.cache(atlas, &path) {
                        assets.scenery.push((request.z, pose, path));
                    }
                }
                Err(error) => assets.textures.report.errors.push(error.to_string()),
            }
        }
        assets.signals.push(SignalHead {
            z: request.z,
            pose: request.pose,
            section: request.section,
            states: states.clone(),
        });
    }
}

fn custom(
    assets: &mut Assets,
    atlas: &mut MeshAtlas,
    vfs: &AssetVfs,
    model: &SignalModel,
) -> Result<States<Arc<Model>>> {
    if model.animated {
        let path = vfs.file(Path::new("."), &model.file)?.0;
        anyhow::ensure!(assets.cache(atlas, &path), "empty signal {}", model.file);
        return Ok(vec![(
            i32::MAX,
            assets.models.get(&path).context("signal model")?.clone(),
        )]);
    }
    let mut objects = BTreeMap::new();
    for (name, glow) in [
        (Some(model.file.as_str()), false),
        (model.glow.as_deref(), true),
    ] {
        let Some(name) = name else { continue };
        let result = numbered_textures(assets, atlas, vfs, name, glow, &mut objects);
        if glow {
            if let Err(error) = result {
                assets.textures.report.failed(name, error.as_ref());
            }
        } else {
            result?;
        }
    }
    Ok(objects.into_iter().collect())
}

// CsvRwRouteParser.Functions.LoadAllTextures: BVE4 signals pair a
// static object with numbered sibling images, optionally a second glow.
fn numbered_textures(
    assets: &mut Assets,
    atlas: &mut MeshAtlas,
    vfs: &AssetVfs,
    name: &str,
    glow: bool,
    states: &mut BTreeMap<i32, Vec<Arc<Model>>>,
) -> Result<()> {
    let file = ["", ".b3d", ".csv", ".x"]
        .into_iter()
        .find_map(|suffix| {
            vfs.file(Path::new("."), &format!("{name}{suffix}"))
                .ok()
                .filter(|f| f.0.is_file())
        })
        .with_context(|| format!("missing signal object {name}"))?
        .0;
    let stem = file
        .file_stem()
        .context("signal name")?
        .to_string_lossy()
        .to_lowercase();
    let folder = file.parent().context("signal folder")?;
    let mut mesh = read_mesh(&file)?;
    let mut variants = BTreeMap::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if !path.extension().is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().to_str(),
                Some("ace" | "bmp" | "dds" | "gif" | "jpg" | "jpeg" | "png" | "tif" | "tiff")
            )
        }) {
            continue;
        }
        let Some(number) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| {
                s.to_lowercase()
                    .strip_prefix(&stem)?
                    .trim()
                    .parse::<i32>()
                    .ok()
            })
            .filter(|&i| i >= 0)
        else {
            continue;
        };
        let texture = vfs
            .file(
                folder,
                path.file_name()
                    .and_then(|s| s.to_str())
                    .context("signal texture name")?,
            )?
            .0;
        variants.insert(number, texture);
    }
    for (number, texture) in variants {
        if glow && !states.contains_key(&number) {
            // C# creates an empty state for a glow without a head.
            states.entry(number).or_default();
            continue;
        }
        for batch in &mut mesh.batches {
            let m = &mut batch.material;
            m.daytime = (!glow).then(|| texture.to_string_lossy().into_owned());
            m.nighttime = None;
            m.transparent_color = (!glow).then_some([0; 3]);
            m.transparent_bmp_only = false;
            if glow {
                m.blend = BlendMode::Additive;
                m.glow_attenuation = GlowAttenuation::DivideExponent4;
                m.glow_half_distance = 200;
            }
        }
        let mut parts = assets.textures.parts_with_role(
            atlas,
            &mesh,
            [false; 2],
            MeshRole::Signal,
            Some(&file),
        )?;
        assets.textures.remember(&parts, &file);
        if glow {
            // LoadAllTextures registers an inverted copy. Keep the regular
            // texture cache intact when another object reuses the same file.
            let mut image = openbve_formats::texture::load_texture(&texture, None)?;
            for pixel in image.rgba.as_chunks_mut::<4>().0 {
                let [r, g, b, _] = *pixel;
                let max = r.max(g).max(b);
                if max != 0 {
                    // OpenBveApi/Textures/Textures.cs InvertLightness.
                    let min = r.min(g).min(b);
                    for channel in &mut pixel[..3] {
                        *channel = (255 - max) + (*channel - min);
                    }
                }
            }
            let id = assets.textures.push_image(image, None);
            for part in &mut parts {
                part.material.day = Some(id);
            }
        }
        states.entry(number).or_default().push(Arc::new(Model {
            declaration: None,
            states: vec![parts],
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbve_formats::route::{parse_route, read_route};
    use openbve_sim::{Controls, Driver, Train, World};

    #[test]
    fn numbered_static_signal_uses_sparse_textures_and_additive_glow() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("route.csv");
        for name in ["face.b3d", "halo.csv"] {
            let mesh = if name.ends_with(".csv") {
                "CreateMeshBuilder\nCube,1,1,1"
            } else {
                "[MeshBuilder]\nCube 1,1,1"
            };
            std::fs::write(dir.path().join(name), mesh)?;
        }
        for (name, color) in [
            ("face0.png", [254u8, 0, 0]),
            ("face 4.png", [0, 253, 0]),
            ("halo4.png", [40, 60, 80]),
        ] {
            image::save_buffer(dir.path().join(name), &color, 1, 1, image::ColorType::Rgb8)?;
        }
        let route = parse_route(
            &path,
            "Signal(9) face;halo\nWith Track\n0,.Pitch 0\n25,.SigF 9;0\n100,.Section 0;3\n200,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        let playback = assets.playback();
        let mut world = World::new(&route);
        let pixels = |world: &World<'_>| -> Result<Vec<[u8; 3]>> {
            let inputs = Inputs {
                initial_aspect: world.initial_signal_aspect(),
                signals: world.signals(),
                ..Default::default()
            };
            let mut colors = Vec::new();
            for draw in playback.scenery(&inputs)? {
                let index = draw.material.and_then(|m| m.day).context("head texture")?.0;
                let rgb: [u8; 3] = assets.textures.images[index].rgba[..3].try_into()?;
                colors.push(rgb);
            }
            Ok(colors)
        };
        assert_eq!(pixels(&world)?, [[0, 253, 0], [175, 195, 215]]);
        world.add(
            Train::new(crate::demo_train()?, 15., 0.)?,
            Driver::Manual(Controls::default()),
        );
        assert_eq!(pixels(&world)?, [[254, 0, 0]]);
        Ok(())
    }

    #[test]
    fn shared_animated_signal_reads_each_actual_section() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("route.csv");
        for (name, red) in [("red", 255), ("green", 0)] {
            std::fs::write(
                dir.path().join(format!("{name}.csv")),
                format!("CreateMeshBuilder\nCube,0.2,0.4,0.1\nSetColor,{red},100,0"),
            )?;
        }
        std::fs::write(
            dir.path().join("lamp.animated"),
            "[Object]\nStates=red.csv,green.csv\nStateFunction=if[section == 4 & pluginstate[80] == 0,1,0]",
        )?;
        let route = parse_route(
            &path,
            "Signal(23).Load lamp.animated\nWith Track\n0,.Pitch 0\n28,.SigF 23;1,.Section 0;1;3;4\n50,.SigF 23;1;2;3;90,.Section 0;1;3;4\n200,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        assert_eq!(assets.signals.len(), 2);
        assert_eq!(assets.signals[0].pose.position.0, DVec3::new(0., 0., 28.));
        assert_eq!(assets.signals[1].pose.position.0, DVec3::new(2., 3., 50.));
        let playback = assets.playback();
        let mut world = World::new(&route);
        let evaluate = |world: &World<'_>, time| -> Result<Vec<u8>> {
            let mut panel = [0; 81];
            panel[80] = i32::from(time == 2.);
            let inputs = Inputs {
                panel: Some(&panel),
                signals: world.signals(),
                time,
                ..Default::default()
            };
            Ok(playback
                .scenery(&inputs)?
                .iter()
                .map(|d| d.color[0])
                .collect())
        };
        assert_eq!(evaluate(&world, 0.)?, [0, 0]);
        let id = world.add(
            Train::new(crate::demo_train()?, 45., 0.)?,
            Driver::Manual(Controls::default()),
        );
        assert_eq!(world.signals()[0].aspect_for(id), 4);
        assert_eq!(evaluate(&world, 1.)?, [255, 0]);
        assert_eq!(evaluate(&world, 2.)?, [255, 255]);
        Ok(())
    }

    #[test]
    fn installed_eal_starter_reacts_to_occupancy() -> Result<()> {
        let Some(path) = std::env::var_os("OPENBVE_LO_WU_ROUTE") else {
            return Ok(());
        };
        let path = Path::new(&path);
        let route = read_route(path, None, 1)?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, path, 4543.)?;
        let playback = assets.playback();
        let signal = playback
            .signals
            .iter()
            .find(|s| s.z == 4628.)
            .context("Lo Wu signal 2510")?;
        assert_eq!(signal.section, 1);
        let mut first = Vec::new();
        for (position, override_aspect, suffix) in [
            (4543., None, "B"),
            (4670., None, "R"),
            (4543., Some(0), "R"),
            (4543., Some(1), "Y"),
            (4543., Some(3), "G"),
            (4543., Some(4), "B"),
        ] {
            let mut live = World::new(&route);
            live.add(
                Train::new(crate::demo_train()?, position, 0.)?,
                Driver::Manual(Controls::default()),
            );
            if let Some(aspect) = override_aspect {
                live.apply_wayside(&[(0, aspect)]);
            }
            let mut draws = Vec::new();
            signal.append(
                &Inputs {
                    signals: live.signals(),
                    time: position,
                    position,
                    ..Default::default()
                },
                None,
                &mut draws,
            )?;
            let objects = &signal.states[0].1;
            let head = objects.first().context("Lo Wu head")?;
            let state = head
                .animation
                .as_ref()
                .context("animation")?
                .borrow()
                .frame
                .context("frame")?
                .state;
            let declaration = head.model.declaration.as_ref().context("declaration")?;
            let name = declaration.states[state as usize]
                .as_deref()
                .context("head state file")?;
            eprintln!(
                "{position} m, section {}, aspect {}, state {state}, {name}, {} instances, {} draws",
                signal.section,
                live.signals()[0].aspect,
                objects.len(),
                draws.len()
            );
            assert!(name.ends_with(&format!("sig_2510_{suffix}.b3d")));
            assert!(!head.model.states[state as usize].is_empty());
            first.push(
                draws
                    .first()
                    .context("signal geometry")?
                    .meshlet
                    .first_index,
            );
        }
        assert_ne!(first[0], first[1]);
        Ok(())
    }

    #[test]
    fn compatibility_head_post_and_implicit_section() -> Result<()> {
        if !crate::ui::asset()
            .join("Compatibility/Signals/Japanese.xml")
            .is_file()
        {
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("route.csv");
        let route = parse_route(
            &path,
            "With Track\n0,.Pitch 0\n30,.Sig -2;;-2;-1;90\n50,.Sig 3;;0;-1\n70,.SigF 2;1;3;2,.Section 0;2;4\n200,.Pitch 0",
            1,
        )?;
        let mut assets = Assets::default();
        assets.load_route(&mut MeshAtlas::default(), &route, &path, 0.)?;
        assert_eq!(assets.signals.len(), 2);
        assert_eq!(assets.signals[0].pose.position.0, DVec3::new(-2., 4.8, 30.));
        assert_eq!(assets.signals[0].section, 1);
        assert_eq!(assets.signals[1].section, 3);
        let defaults = Compatibility::load("Japanese")?;
        let kcr = Compatibility::load("KCR")?;
        assert_eq!(kcr.set.name, "KCR");
        assert_ne!(kcr.set.heads[0], defaults.set.heads[0]);
        let mut alternate = Assets::default();
        let mut kcr_atlas = MeshAtlas::default();
        let states = kcr.load_head(&mut alternate, &mut kcr_atlas, 0)?;
        assert!(states.iter().all(|(_, models)| !models.is_empty()));
        assert!(!kcr_atlas.indices().is_empty());
        assert!(
            alternate
                .models
                .keys()
                .any(|path| path.to_string_lossy().contains("KCR"))
        );
        let mut check = Assets::default();
        let mut atlas = MeshAtlas::default();
        for (index, count) in [2, 2, 3, 4, 4, 5, 5, 6, 3].into_iter().enumerate() {
            let states = defaults.load_head(&mut check, &mut atlas, index as i32)?;
            assert_eq!(states.len(), count);
            assert!(states.iter().all(|(_, objects)| !objects.is_empty()));
        }
        assert!(check.textures.report.missing.is_empty());
        assert!(check.textures.report.errors.is_empty());
        assert_eq!(assets.scenery.len(), 1);
        assert_eq!(assets.scenery[0].1.position.0, DVec3::new(-2., 0., 30.));
        assert_eq!(assets.scenery[0].1.orientation.direction, DVec3::Z);
        let world = World::new(&route);
        let playback = assets.playback();
        assert!(
            playback.report.errors.is_empty(),
            "{:?}",
            playback.report.errors
        );
        let ctx = Inputs {
            signals: world.signals(),
            ..Default::default()
        };
        let draws = playback.scenery(&ctx)?;
        assert!(
            draws
                .iter()
                .filter(|d| d.material.and_then(|m| m.day).is_some())
                .count()
                >= 2
        );
        Ok(())
    }
}
