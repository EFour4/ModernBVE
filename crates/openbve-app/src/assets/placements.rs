//! CsvRwRouteParser.ApplyRouteData.cs:663-967. Place repeated models and
//! free objects on the original block chord before follower smoothing.
use super::*;
use openbve_formats::route::Side;

pub(super) fn populate(
    assets: &mut Assets,
    atlas: &mut MeshAtlas,
    r: &Route,
    vfs: &AssetVfs,
    center: f64,
) -> Result<()> {
    let mut loaded = HashMap::new();
    let mut signals = Vec::new();
    // The train can move all the way to the stream hold boundary. Preserve
    // the requested sight distance even there, plus one frame of travel.
    let radius =
        page_reserve(assets.viewing.metres()) + assets.viewing.metres() + CASTER_MARGIN + 16.;
    let mut add = |kind: &'static str, model: i32, subtype: i32, z: f64, pose: Pose| {
        if (z - center).abs() > radius {
            return;
        }
        let path = loaded.entry((kind, model, subtype)).or_insert_with(|| {
            let name = r
                .settings
                .structures
                .get(&(kind.to_owned(), model, subtype))?;
            let role = match kind {
                "rail" => MeshRole::Rail,
                "pole" => MeshRole::CatenaryOrPole,
                _ => MeshRole::General,
            };
            match vfs.file(Path::new("."), name) {
                Ok(file) => assets
                    .cache_with_role(atlas, &file.0, role)
                    .then_some(file.0),
                Err(error) => {
                    assets.textures.report.failed(name, &error);
                    eprintln!("Skipping {kind} {name}: {error}");
                    None
                }
            }
        });
        if let Some(path) = path {
            assets.scenery.push((z, pose, path.clone()));
        }
    };
    for (i, block) in r.blocks.iter().enumerate() {
        let (start, position, orientation) = r
            .track
            .block_pose(BlockIndex(i))
            .context("route block pose")?;
        if (start.0 - center).abs() > radius + r.settings.config.interval.0 {
            continue;
        }
        let direction = orientation.direction * DVec3::new(1., 0., 1.);
        let ground = Pose {
            position: WorldPos64(position.0 - DVec3::Y * block.height),
            orientation: Orientation64::from_direction_up(direction, DVec3::Y)
                .context("ground chord")?,
        };
        add("ground", block.ground, 0, start.0, ground);
        let rail_pose = |id: RailId| {
            if id.0 < 0 {
                return Some(ground);
            }
            if id.0 == 0 {
                return Some(Pose {
                    position,
                    orientation,
                });
            }
            r.secondary.get(&id)?.iter().rev().find_map(|track| {
                let elements = track.elements();
                let j = elements
                    .binary_search_by(|e| e.start.0.total_cmp(&start.0))
                    .ok()?;
                let e = elements.get(j)?;
                Some(Pose {
                    position: e.position,
                    orientation: e.orientation,
                })
            })
        };
        for (&id, rail) in &block.rails {
            if !rail.active {
                continue;
            }
            let Some(base) = rail_pose(id) else {
                continue;
            };
            add("rail", rail.model, 0, start.0, base);
            for (barriers, left, right) in [
                (&block.walls, "walll", "wallr"),
                (&block.dikes, "dikel", "diker"),
            ] {
                if let Some(barrier) = barriers.get(&id) {
                    if matches!(barrier.side, Side::Left | Side::Both) {
                        add(left, barrier.model, 0, start.0, base);
                    }
                    if matches!(barrier.side, Side::Right | Side::Both) {
                        add(right, barrier.model, 0, start.0, base);
                    }
                }
            }
            if let Some(pole) = block.poles.get(&id).filter(|p| p.placed_at(start)) {
                // Structures/Route/Pole.cs:20-56
                let mut mount = base;
                if pole.mode == 0 {
                    if pole.location > 0. {
                        mount.orientation.side *= -1.;
                    }
                } else {
                    mount.position.0 -= ground.orientation.side * pole.location * 3.8;
                }
                add("pole", pole.mode, pole.model, start.0, mount);
            }
        }
        for obj in &block.objects {
            let (rail, position, model, pose) = match obj {
                Object::Free {
                    rail,
                    position,
                    model,
                    pose,
                } => (*rail, *position, *model, pose),
                Object::Signal {
                    show: true,
                    position,
                    model,
                    pose,
                    ..
                } => (RailId(0), *position, *model, pose),
                _ => continue,
            };
            let Some(base) = rail_pose(rail) else {
                continue;
            };
            let offset = DVec3::new(pose.offset.x, pose.offset.y, position.0 - start.0);
            let a = pose.angles;
            let local =
                Orientation64::from_yaw_pitch_roll(Radians64(a.x), Radians64(a.y), Radians64(a.z));
            let frame = base.orientation;
            let world = Pose {
                position: WorldPos64(base.position.0 + frame.transform_vector(offset)),
                orientation: Orientation64 {
                    side: frame.transform_vector(local.side),
                    up: frame.transform_vector(local.up),
                    direction: frame.transform_vector(local.direction),
                },
            };
            if let Object::Signal {
                compatibility,
                section,
                post,
                ..
            } = obj
            {
                if (position.0 - center).abs() <= radius {
                    signals.push(signals::Request {
                        z: position.0,
                        pose: world,
                        section: *section,
                        model,
                        compatibility: *compatibility,
                        post: post.then(|| Pose {
                            position: WorldPos64(
                                base.position.0
                                    + frame.transform_vector(DVec3::new(offset.x, 0., offset.z)),
                            ),
                            orientation: frame,
                        }),
                    });
                }
            } else {
                add("freeobj", model, 0, position.0, world);
            }
        }
    }
    signals::place(assets, atlas, r, vfs, signals);
    Ok(())
}
