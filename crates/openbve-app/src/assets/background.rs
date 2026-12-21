//! Camera-centred, world-oriented background cylinder. The reference uses
//! OpenGL's negative view Z. Our geometry is in the simulator's +Z space.
use super::{Part, Textures};
use anyhow::Result;
use glam::{DVec2, DVec3};
use openbve_formats::{
    Material, MaterialBatch, MeshVertex, StaticMesh32,
    route::{Background, Event, Route, SkyAsset},
    texture::TextureSlot,
    vfs::AssetVfs,
};
use openbve_math::Orientation64;
use openbve_render::{Draw, Placement, Pose, Surface, geometry::MeshAtlas};
use std::{f64::consts::PI, path::Path};

// CsvRwRouteParser.ApplyRouteData.cs:115-151,275-305. The format loader
// has already snapped Track.Back changes to the start of the authored block.
pub(super) fn active(route: &Route, center: f64) -> Option<&Background> {
    let backgrounds = &route.settings.backgrounds;
    let selected = route
        .events
        .iter()
        .rev()
        .find_map(|event| match event.kind {
            Event::Background(id) if event.position.0 <= center => backgrounds.get(&id),
            _ => None,
        });
    selected.or_else(|| backgrounds.get(&0)).or_else(|| {
        // The C# dictionary's first entry follows declaration order.
        route
            .commands
            .iter()
            .filter(|command| command.name == "structure.background")
            .find_map(|command| backgrounds.get(command.indices.first().unwrap_or(&0)))
    })
}

pub(super) fn load(
    textures: &mut Textures,
    atlas: &mut MeshAtlas,
    route: &Route,
    vfs: &AssetVfs,
    center: f64,
    viewing: super::ViewingDistance,
) -> Result<(Vec<Part>, bool)> {
    let Some(bg) = active(route, center) else {
        return Ok((Vec::new(), false));
    };
    // DynamicBackground.cs:28-49. Snapshot the scheduled texture for the
    // page's initial time. XML asset names are already relative to their XML.
    let time = route.settings.start_time.unwrap_or(0.) % 86400.;
    let frame = bg
        .frames
        .iter()
        .rev()
        .find(|frame| frame.time <= time)
        .or_else(|| bg.frames.first());
    let (path, repetitions, aspect) = if let Some(frame) = frame {
        let SkyAsset::Texture(path) = &frame.asset else {
            eprintln!("Skipping object-based background {}", bg.file);
            return Ok((Vec::new(), false));
        };
        (path.clone(), frame.repetitions, false)
    } else {
        if bg.file.is_empty() {
            return Ok((Vec::new(), false));
        }
        let path = match vfs.file(Path::new("."), &bg.file) {
            Ok(path) => path,
            Err(error) => {
                eprintln!("Skipping background {}: {error}", bg.file);
                return Ok((Vec::new(), false));
            }
        };
        (
            path.0.to_string_lossy().into_owned(),
            f64::from(bg.repetitions),
            bg.keep_aspect,
        )
    };
    if !repetitions.is_finite() || repetitions == 0. {
        eprintln!("Invalid background repetition count for {path}");
        return Ok((Vec::new(), false));
    }
    // Backgrounds/Background.cs:111-165 uses RepeatClamp and a white tint.
    let material = Material {
        daytime: Some(path),
        disable_lighting: true,
        no_shadow: true,
        wrap: Some([true, false]),
        ..Default::default()
    };
    let Some(image) = textures
        .resolve(&material, TextureSlot::Daytime)
        .and_then(|id| textures.images.get(id.0))
    else {
        return Ok((Vec::new(), false));
    };
    let dark = is_dark_background(image);
    let mut mesh = cylinder(material, repetitions, aspect, [image.width, image.height]);
    for vertex in &mut mesh.vertices {
        vertex.position *= viewing.sky_scale();
    }
    Ok((textures.parts(atlas, &mesh, [false; 2])?, dark))
}

/// Detect dark/black tunnel sky backgrounds (e.g. `black.png` / `tunnel.bmp`)
/// by sampling up to 256 pixels across the active `Track.Back` texture.
fn is_dark_background(image: &openbve_formats::RawImageRgba8) -> bool {
    let pixels = image.rgba.as_chunks::<4>().0;
    if pixels.is_empty() {
        return false;
    }
    let step = (pixels.len() / 256).max(1);
    let mut sum = 0.0f64;
    let mut count = 0u32;
    for &[r, g, b, _] in pixels.iter().step_by(step) {
        sum += 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
        count += 1;
    }
    count > 0 && (sum / f64::from(count)) < 18.0
}

// LibRender2/openGL/VertexArrayObject.cs:421-526. The cylinder radius is
// arbitrary in the reference. The base model and 1 km far plane scale together.
fn cylinder(
    material: Material,
    repetitions: f64,
    aspect: bool,
    [width, height]: [u32; 2],
) -> StaticMesh32 {
    const N: u32 = 32;
    let half = if aspect {
        PI * f64::from(height) / (f64::from(width) * repetitions)
    } else {
        0.25
    };
    // C# disables depth writes for the background. Here it shares scene depth.
    // Keep the authored horizon and wall UVs, but push the cap centres out so
    // they cannot cover geometry within 220 m. Bound extreme aspect ratios
    // to keep the side walls beyond 400 m and corners inside the far plane.
    let radius = (900. / (1.5 * half).hypot(1.)).max(400.);
    let bottom = (-0.5 * half * radius).clamp(-260., 260.);
    let top = (1.5 * half * radius).clamp(-780., 780.);
    let cap = |height: f64| DVec3::Y * height.abs().max(600.).copysign(height);
    let step = repetitions / f64::from(N);
    let ring = |i: u32| {
        let angle = 5. * PI / 6. + (2. * f64::from(i % N) - 1.) * PI / f64::from(N);
        // NewRenderer.cs:117 negates the camera's Z when constructing LookAt.
        DVec3::new(radius * angle.cos(), 0., -radius * angle.sin())
    };
    let vertex = |p: DVec3, u, v| MeshVertex {
        position: p,
        normal: -p.normalize_or_zero(),
        uv: DVec2::new(u, v),
        ..Default::default()
    };
    let mut mesh = StaticMesh32::default();
    for i in 0..N {
        let u = (0.5 - f64::from(i)) * step;
        let a = ring(i);
        let b = ring(i + 1);
        mesh.vertices.extend([
            vertex(a.with_y(top), u, 0.005),
            vertex(a.with_y(bottom), u, 0.995),
            vertex(b.with_y(bottom), u - step, 0.995),
            vertex(b.with_y(top), u - step, 0.005),
            vertex(cap(top), u - 0.5 * step, 0.1),
            vertex(cap(bottom), u - 0.5 * step, 0.9),
        ]);
        mesh.indices
            .extend([0, 1, 2, 0, 2, 3, 0, 3, 4, 5, 2, 1].map(|j| i * 6 + j));
        // Give each sector its own frustum bounds, especially behind the eye.
        mesh.batches.push(MaterialBatch {
            first_index: i * 12,
            index_count: 12,
            double_sided: true,
            material: material.clone(),
        });
    }
    mesh
}

pub(super) fn draw(parts: &[Part], eye: Pose) -> Vec<Draw<'_>> {
    let placement = Placement::Fixed(Pose {
        position: eye.position,
        orientation: Orientation64::IDENTITY,
    });
    // Cap tips lie on the vertical axis. Without this horizontal half-space
    // check, even sectors behind the viewer can fill every GPU tile. At the
    // app's 45 degree vertical FOV (16:9), the diagonal half-angle is under
    // 41 degrees. Keep both hemispheres when looking steeply up or down.
    let forward = eye.orientation.direction;
    parts
        .iter()
        .filter(|part| {
            let m = &part.meshlet;
            let heading = forward.with_y(0.).as_vec3();
            let far = (heading * m.min).max(heading * m.max);
            forward.y.abs() >= 0.5 || far.x + far.z > 0.
        })
        .map(|part| Draw {
            meshlet: &part.meshlet,
            placement,
            color: part.color,
            surface: Surface::Opaque,
            mip: None,
            material: Some(part.material),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use openbve_math::{Radians64, WorldPos64};

    #[test]
    fn retained_background_matches_vao_seam_caps_and_aspect() {
        let mesh = cylinder(Material::default(), 6., false, [1280, 640]);
        assert_eq!(mesh.indices.len(), 32 * 12);
        let first = mesh.vertices[0];
        assert_eq!(first.uv, DVec2::new(0.09375, 0.005));
        assert_eq!(mesh.vertices[1].uv.y, 0.995);
        assert_eq!(mesh.vertices[4].uv, DVec2::new(0., 0.1));
        assert_eq!(mesh.vertices[5].uv, DVec2::new(0., 0.9));
        assert!(mesh.vertices[5].position.length() > 220.);
        assert_eq!(mesh.vertices[31 * 6 + 3].position, first.position);
        assert_eq!(mesh.vertices[31 * 6 + 3].uv.x, first.uv.x - 6.);
        let radius = first.position.x.hypot(first.position.z);
        assert!((first.position.y / radius - 0.375).abs() < 1e-10);
        assert!((mesh.vertices[1].position.y / radius + 0.125).abs() < 1e-10);
        assert!(first.position.x < 0. && first.position.z < 0.);
        let aspect = cylinder(Material::default(), 1., true, [6000, 480]);
        let top = aspect.vertices[0].position;
        assert!((top.y / top.x.hypot(top.z) - 0.12 * PI).abs() < 1e-10);
    }

    #[test]
    fn track_back_selects_world_aligned_sky_at_block_start() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path();
        for (name, color) in [("Day.png", [76, 143, 251]), ("night.png", [0, 1, 2])] {
            image::save_buffer(folder.join(name), &color, 1, 1, image::ColorType::Rgb8)?;
        }
        let route = openbve_formats::route::parse_route(
            &folder.join("route.csv"),
            "Texture.Background(13) DAY.PNG\nTexture.Background(13).X 1\nTexture.Background(2) night.png\nWith Track\n0,.Back 13\n55,.Back 2\n100,.Pitch 0",
            1,
        )?;
        let mut textures = Textures::default();
        let mut atlas = MeshAtlas::default();
        let vfs = AssetVfs::new(folder)?;
        let (parts, dark_day) = load(
            &mut textures,
            &mut atlas,
            &route,
            &vfs,
            49.,
            Default::default(),
        )?;
        assert!(!dark_day);
        assert_eq!(textures.images[0].rgba, [76, 143, 251, 255]);
        let eye = Pose {
            position: WorldPos64(DVec3::new(0., 3., 120_000.)),
            orientation: Orientation64::from_yaw_pitch_roll(
                Radians64(1.),
                Radians64(0.),
                Radians64(0.),
            ),
        };
        let draws = draw(&parts, eye);
        let sky = draws.first().context("missing background")?;
        assert_eq!(
            sky.material.context("missing sky texture")?.wrap,
            [true, false]
        );
        let Placement::Fixed(p) = sky.placement else {
            anyhow::bail!("sky camera translation")
        };
        assert_eq!(p.position.0, eye.position.0);
        assert_eq!(p.orientation.direction, DVec3::Z);
        let (_, dark_night) = load(
            &mut textures,
            &mut atlas,
            &route,
            &vfs,
            50.,
            Default::default(),
        )?;
        assert!(dark_night);
        assert_eq!(textures.images[1].rgba, [0, 1, 2, 255]);
        Ok(())
    }
}
