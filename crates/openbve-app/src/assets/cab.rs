//! Train.OpenBve/Plugin.cs:587–614 installs panel.animated in the driver
//! car's interior group. CarBase.cs:713–754,815–857 places 3D elements
//! relative to the car centre and applies car brightness to the result.
use super::{Draw, Inputs, Instance, MeshAtlas, Model, Placement, Playing, Pose, Textures};
use anyhow::{Context, Result};
use openbve_formats::{animated::load_animated, vfs::combine_file};
use std::{cell::RefCell, path::Path, sync::Arc};

// FunctionScripts.cs:1230–1240 returns zero for every SafetyPluginState
// query without an attached panel. When the train has no plugin,
// selectors built solely from these reads and pure arithmetic are constant.
// Keep all slots for time, doors, random values, previous state and other
// changing inputs. AnimatedObject.cs:254–256 rounds before checking bounds.
fn fixed_state(declaration: &openbve_formats::animated::ObjectBlock) -> Option<f64> {
    use openbve_formats::script::{Instruction::*, ScriptState, Variable};
    let Some(selector) = &declaration.state_function else {
        return Some(0.);
    };
    if selector.instructions().iter().any(|op| {
        !matches!(
            op,
            Constant(_)
                | Query(Variable::SafetyPluginState)
                | Add
                | Subtract
                | Multiply
                | Divide
                | Mod
                | Not
                | Equal
                | Unequal
                | Less
                | Greater
                | LessEqual
                | GreaterEqual
                | And
                | Or
                | Negate
                | Conditional
        )
    }) {
        return None;
    }
    Some(
        selector
            .evaluate(&mut Inputs::default(), &mut ScriptState::default(), 0.)
            .round_ties_even(),
    )
}

pub(super) fn load(
    textures: &mut Textures,
    atlas: &mut MeshAtlas,
    source: &Path,
    live_panel: bool,
) -> Result<Vec<Instance>> {
    let folder = if source.is_file() {
        source.parent().context("cab directory")?
    } else {
        source
    };
    let mut files = Vec::new();
    if source.is_file() {
        files.push(source.to_path_buf());
    } else {
        for name in ["panel.xml", "panel.animated.xml", "panel.animated"] {
            let path = combine_file(folder, name)?.0;
            if path.is_file() {
                files.push(path);
            }
        }
    }
    for path in files {
        let paths = if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
        {
            match openbve_formats::cab::animated_includes(&path, folder) {
                Ok(paths) => paths,
                Err(error) => {
                    eprintln!("{}: {error}", path.display());
                    continue;
                }
            }
        } else {
            vec![path]
        };
        let mut instances = Vec::new();
        for path in paths {
            match load_collection(textures, atlas, &path, live_panel) {
                Ok(mut entries) => instances.append(&mut entries),
                Err(error) => eprintln!("{}: {error:#}", path.display()),
            }
        }
        if !instances.is_empty() {
            return Ok(instances);
        }
    }
    Ok(Vec::new())
}

fn load_collection(
    textures: &mut Textures,
    atlas: &mut MeshAtlas,
    path: &Path,
    live_panel: bool,
) -> Result<Vec<Instance>> {
    let collection =
        load_animated(path, None).with_context(|| format!("loading {}", path.display()))?;
    for warning in collection.warnings {
        eprintln!(
            "{}:{} {}",
            warning.path.display(),
            warning.line,
            warning.message
        );
    }
    // The train loader installs only Objects from the animated collection.
    // Sound objects and their buffers belong to the audio host.
    let mut instances = Vec::with_capacity(collection.objects.len());
    for object in collection.objects {
        let declaration = object.declaration;
        if let Some((_, script)) = declaration.external_scripts.first() {
            eprintln!("Skipping cab element with external script {script}");
            continue;
        }
        let repeat = declaration.texture_repeat();
        let mut states = Vec::with_capacity(object.states.len());
        let fixed = if live_panel {
            None
        } else {
            fixed_state(&declaration)
        };
        for (index, state) in object.states.into_iter().enumerate() {
            if fixed.is_some_and(|value| value != index as f64) {
                states.push(Vec::new());
                continue;
            }
            let Some(mut mesh) = state else {
                states.push(Vec::new());
                continue;
            };
            if let Some(Some(source)) = object.sources.get(index) {
                mesh.apply_legacy_lighting(source, textures.legacy_lighting);
            }
            // Interior geometry is local to the cab camera. Keep it out of
            // world shadow passes and reuse the page's decoded texture cache.
            for batch in &mut mesh.batches {
                batch.material.no_shadow = true;
            }
            let parts = textures.parts(atlas, &mesh, repeat)?;
            if let Some(Some(source)) = object.sources.get(index) {
                textures.remember(&parts, source);
            }
            states.push(parts);
        }
        let instance = declaration
            .clone()
            .into_instance_at(openbve_math::TrackDistance(0.));
        instances.push(Instance {
            model: Arc::new(Model {
                declaration: Some(declaration),
                states,
            }),
            animation: Some(RefCell::new(Playing {
                instance,
                frame: None,
                last_time: None,
            })),
        });
    }
    Ok(instances)
}

pub(super) fn draw<'a>(
    instances: &'a [Instance],
    inputs: &Inputs,
    base: Pose,
    previous: Pose,
    mut trace: Option<&mut Vec<super::CabGlyph>>,
) -> Result<Vec<Draw<'a>>> {
    let mut draws = Vec::new();
    let mut inputs = *inputs;
    inputs.snapshot = trace.is_some();
    for instance in instances {
        let start = draws.len();
        instance.append(
            &inputs,
            Placement::Moving {
                current: base,
                previous,
            },
            &mut draws,
            None,
        )?;
        if let Some(trace) = trace.as_deref_mut()
            && let Some(material) = draws.get(start).and_then(|draw| draw.material.as_ref())
            && let Some(animation) = &instance.animation
            && let Some(frame) = animation.try_borrow()?.frame
            && let Some(decl) = instance.model.declaration.as_ref()
            && let Some(Some(name)) = decl.states.get(frame.state as usize)
        {
            trace.push(super::CabGlyph {
                name: name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(name)
                    .to_ascii_lowercase(),
                v: material.texture_shift[1],
                angle_x: frame.angles.x,
            });
        }
    }
    Ok(draws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use openbve_math::{Orientation64, WorldPos64};

    fn centre(z: f64) -> Pose {
        Pose {
            position: WorldPos64(DVec3::Z * z),
            orientation: Orientation64::IDENTITY,
        }
    }

    #[test]
    fn timetable_override_follows_each_cab_state_and_channel() -> Result<()> {
        let train = tempfile::tempdir()?;
        let folder = train.path();
        std::fs::write(
            folder.join("panel.animated"),
            "[Object]\nStates=blank.csv,board.csv\nTextureOverride=Timetable",
        )?;
        std::fs::write(folder.join("blank.csv"), "; hidden")?;
        std::fs::write(folder.join("board.csv"), "CreateMeshBuilder\nCube,1,1,1")?;
        let mut textures = Textures::default();
        let instances = load(&mut textures, &mut MeshAtlas::default(), folder, false)?;
        let at = centre(25.);
        let mut inputs = Inputs::default();
        assert!(draw(&instances, &inputs, at, at, None)?.is_empty());
        inputs.timetable = true;
        inputs.overrides = [
            Some(super::super::ImageId(3)),
            Some(super::super::ImageId(4)),
        ];
        inputs.night = 0.5;
        inputs.time = 1.;
        let board = draw(&instances, &inputs, at, at, None)?;
        let material = board
            .first()
            .and_then(|d| d.material)
            .context("visible 3D timetable")?;
        assert_eq!([material.day, material.night], inputs.overrides);
        assert_eq!(material.night_blend, 0.5);
        inputs.time = 2.;
        inputs.overrides[0] = Some(super::super::ImageId(5));
        let next = draw(&instances, &inputs, at, at, None)?;
        let material = next
            .first()
            .and_then(|d| d.material)
            .context("new station")?;
        assert_eq!([material.day, material.night], inputs.overrides);
        Ok(())
    }
    #[test]
    fn animated_interior_follows_car_and_selects_door_state() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let mut textures = Textures::default();
        let mut atlas = MeshAtlas::default();
        assert!(load(&mut textures, &mut atlas, path, false)?.is_empty());
        std::fs::write(
            path.join("Panel.Animated"),
            "[Include]\nPosition = 1,2,10\nconsole.animated",
        )?;
        std::fs::write(
            path.join("console.animated"),
            "[Object]\nPosition=0.5,0,0\nStates=meter.csv,blank.csv\nStateFunction=ceiling[doors]",
        )?;
        std::fs::write(
            path.join("meter.csv"),
            "CreateMeshBuilder\nCube,0.1,0.1,0.1\nLoadTexture,dial.png,lit.png",
        )?;
        std::fs::write(path.join("blank.csv"), ";hidden")?;
        for (name, color) in [("dial.png", [4u8, 5, 6]), ("lit.png", [210, 211, 212])] {
            image::save_buffer(path.join(name), &color, 1, 1, image::ColorType::Rgb8)?;
        }
        let instances = load(&mut textures, &mut atlas, path, false)?;
        let mut inputs = Inputs {
            night: 0.75,
            ..Default::default()
        };
        let draws = draw(&instances, &inputs, centre(40.), centre(39.), None)?;
        let first = draws.first().context("cab dial")?;
        let material = first.material.context("cab textures")?;
        assert_eq!(textures.images.len(), 2);
        assert!(material.day.is_some() && material.night.is_some());
        assert_eq!(material.night_blend, 0.75);
        let Placement::Moving { current, previous } = first.placement else {
            anyhow::bail!("cab must follow driver car");
        };
        assert_eq!(current.position.0, DVec3::new(1.5, 2., 50.));
        assert_eq!(previous.position.0, DVec3::new(1.5, 2., 49.));
        inputs.doors = [0.25, 0.];
        inputs.time = 1.;
        assert!(draw(&instances, &inputs, centre(41.), centre(40.), None)?.is_empty());
        Ok(())
    }

    #[test]
    fn disconnected_plugin_selects_zero_without_loading_unreachable_displays() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(
            path.join("panel.animated"),
            "[Object]\nStates=off.csv,on.csv\nStateFunction=Mod[1 * pluginstate[53],2]\n[Object]\nStates=on.csv,off.csv\nStateFunction=!pluginstate[70]",
        )?;
        for (name, value) in [("off", 0u8), ("on", 255)] {
            std::fs::write(
                path.join(format!("{name}.csv")),
                format!("CreateMeshBuilder\nCube,1,1,1\nLoadTexture,{name}.png"),
            )?;
            image::save_buffer(
                path.join(format!("{name}.png")),
                &[value; 3],
                1,
                1,
                image::ColorType::Rgb8,
            )?;
        }
        let mut textures = Textures::default();
        let instances = load(&mut textures, &mut MeshAtlas::default(), path, false)?;
        assert_eq!(textures.images.len(), 1);
        assert_eq!(textures.images[0].rgba, [0, 0, 0, 255]);
        assert!(instances[0].model.states[1].is_empty());
        assert!(instances[1].model.states[0].is_empty());
        assert!(!instances[1].model.states[1].is_empty());
        let instances = load(&mut textures, &mut MeshAtlas::default(), path, true)?;
        let mut panel = [0; 71];
        panel[53] = 1;
        panel[70] = 1;
        let inputs = Inputs {
            panel: Some(&panel),
            cars: 1,
            ..Default::default()
        };
        let draws = draw(&instances, &inputs, centre(0.), centre(0.), None)?;
        assert_eq!(textures.images.len(), 2);
        assert!(!draws.is_empty());
        assert!(
            draws
                .iter()
                .all(|d| d.material.and_then(|m| m.day) == Some(super::super::ImageId(1)))
        );
        Ok(())
    }

    #[test]
    fn page_switch_preserves_the_live_speed_and_damped_target_needles() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(
            path.join("panel.animated"),
            "[Object]\nStates=speed.csv\nRotateXFunction=-3.678+abs[speedometer]*0.0945\n\
             [Object]\nStates=target.csv\nRotateXFunction=-3.678+pluginstate[11]/5.16*0.14\nRotateXDamping=1,0.8",
        )?;
        for name in ["speed.csv", "target.csv"] {
            std::fs::write(path.join(name), "CreateMeshBuilder\nCube,1,1,1")?;
        }
        let page = || -> Result<super::super::Playback> {
            let mut assets = super::super::Assets::default();
            assets.load_cab(&mut MeshAtlas::default(), path, true)?;
            Ok(assets.playback())
        };
        let reference = page()?;
        let mut active = page()?;
        let mut panel = [0; 12];
        panel[11] = 70;
        for step in 0..=60 {
            if step == 45 {
                let mut next = page()?;
                next.continue_cab(&mut active);
                active = next;
            }
            let inputs = Inputs {
                time: f64::from(step) / 10.,
                speed: 20.,
                panel: Some(&panel),
                ..Default::default()
            };
            let sample = |scene: &super::super::Playback| -> Result<Vec<f64>> {
                scene.cab(&inputs, centre(0.), centre(0.), None)?;
                scene
                    .cab
                    .iter()
                    .map(|part| {
                        Ok(part
                            .animation
                            .as_ref()
                            .context("animation")?
                            .try_borrow()?
                            .frame
                            .context("frame")?
                            .angles
                            .x)
                    })
                    .collect()
            };
            let actual = sample(&active)?;
            assert_eq!(actual, sample(&reference)?);
            assert_eq!(actual.len(), 2);
            assert!((actual[0] - (-3.678 + 20. * 0.0945)).abs() < 1e-9);
            if step == 45 {
                assert!(actual[1].abs() > 1.);
            }
        }
        Ok(())
    }

    #[test]
    fn independent_capture_refreshes_panel_and_damped_needle_after_time_skip() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        std::fs::write(
            path.join("panel.animated"),
            "[Object]\nStates=off.csv,on.csv\nStateFunction=pluginstate[70]\nRefreshRate=0.8\nRotateXFunction=pluginstate[11]\nRotateXDamping=1,0.8",
        )?;
        for name in ["off.csv", "on.csv"] {
            std::fs::write(path.join(name), "CreateMeshBuilder\nCube,1,1,1")?;
        }
        let cab = load(
            &mut Textures::default(),
            &mut MeshAtlas::default(),
            path,
            true,
        )?;
        let mut panel = [0; 71];
        for (time, state, name) in [(1., 0, "off.csv"), (151., 1, "on.csv")] {
            panel[70] = state;
            panel[11] = state * 2;
            let inputs = Inputs {
                time,
                panel: Some(&panel),
                ..Default::default()
            };
            let mut trace = Vec::new();
            draw(&cab, &inputs, centre(0.), centre(0.), Some(&mut trace))?;
            let glyph = trace.first().context("missing cab object")?;
            assert_eq!(glyph.name, name);
            assert_eq!(glyph.angle_x, f64::from(panel[11]));
        }
        Ok(())
    }

    #[test]
    fn installed_panel_has_textured_geometry() -> Result<()> {
        let Some(folder) = std::env::var_os("OPENBVE_TEST_PANEL") else {
            return Ok(());
        };
        let mut textures = Textures::default();
        let mut atlas = MeshAtlas::default();
        let instances = load(&mut textures, &mut atlas, Path::new(&folder), false)?;
        let draws = draw(
            &instances,
            &Inputs {
                cars: 8,
                ..Default::default()
            },
            centre(42.),
            centre(41.),
            None,
        )?;
        let bytes: usize = textures.images.iter().map(|i| i.rgba.len()).sum();
        eprintln!(
            "{} cab objects, {} draws, {} textures ({} MiB), {} triangles",
            instances.len(),
            draws.len(),
            textures.images.len(),
            bytes / 1048576,
            atlas.indices().len() / 3
        );
        assert!(
            draws
                .iter()
                .any(|d| d.material.is_some_and(|m| m.day.is_some()))
        );
        Ok(())
    }
}
