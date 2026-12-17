use crate::{
    Camera,
    desktop::{DesktopDevice, Output, View},
};
use anyhow::{Context, Result};
use glam::{DVec3, Vec3};
use openbve_formats::{
    MeshVertex, StaticMesh32,
    route::{Route, Side},
    train::{CarIndex, TrainDat},
};
use openbve_math::{DepthMode, Orientation64, Radians64, TrackDistance, perspective_lh};
use openbve_render::{
    Draw, Placement, Pose, Surface,
    geometry::{MeshAtlas, Meshlet},
    lighting::{LitRenderer, RoutePage, Scene},
};
use openbve_rhi::AccelerationDevice;
use openbve_sim::{Train, TrainId, World};

fn pose(route: &Route, z: f64) -> Result<Pose> {
    let (position, orientation) = route.track.follow(TrackDistance(z), false)?.banked_pose();
    Ok(Pose {
        position,
        orientation,
    })
}
fn offset(mut pose: Pose, local: DVec3) -> Pose {
    pose.position.0 += pose.orientation.transform_vector(local);
    pose
}

pub fn eye(route: &Route, t: &Train, camera: Camera, anchor: f64, alpha: f64) -> Result<Pose> {
    let cab = t.specification().cab;
    let driver = t.render(cab.car, alpha).context("missing driver")?;
    let center = pose(route, driver.position.0)?;
    match camera {
        Camera::Cab => Ok(offset(center, cab.position)),
        Camera::Exterior | Camera::Track => {
            let mut eye = if camera == Camera::Track {
                offset(pose(route, anchor)?, DVec3::new(6., 2.5, 0.))
            } else {
                offset(center, DVec3::new(-7., 5., -18.))
            };
            let target = offset(center, DVec3::new(0., 1.5, 0.));
            eye.orientation =
                Orientation64::from_direction_up(target.position.0 - eye.position.0, DVec3::Y)
                    .context("invalid camera direction")?;
            Ok(eye)
        }
    }
}

// Simple trackside geometry is always available, even for a route without object files.
fn cuboid(atlas: &mut MeshAtlas, size: DVec3) -> Result<Meshlet> {
    let mut mesh = StaticMesh32::default();
    for (n, u, v) in [
        (DVec3::X, DVec3::Y, DVec3::Z),
        (DVec3::Y, DVec3::Z, DVec3::X),
        (DVec3::Z, DVec3::X, DVec3::Y),
    ] {
        for sign in [-1., 1.] {
            let normal = n * sign;
            let start = mesh.vertices.len() as u32;
            for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                mesh.vertices.push(MeshVertex {
                    position: (normal + u * x * sign + v * y) * size * 0.5,
                    normal,
                    ..Default::default()
                });
            }
            mesh.indices.extend([0, 1, 2, 2, 3, 0].map(|i| i + start));
        }
    }
    atlas
        .insert(&mesh)?
        .into_iter()
        .next()
        .and_then(|batch| batch.lods.into_iter().next())
        .and_then(|lod| lod.meshlets.into_iter().next())
        .context("empty generated mesh")
}

pub struct Models {
    bed: Meshlet,
    rail: Meshlet,
    ground: Meshlet,
    platform: Meshlet,
    body: Meshlet,
    windows: Meshlet,
    marker: Meshlet,
    signal: Meshlet,
}

impl Models {
    pub fn build(atlas: &mut MeshAtlas, d: &TrainDat) -> Result<Self> {
        let mut block = |x, y, z| cuboid(atlas, DVec3::new(x, y, z));
        let car = &d.car;
        Ok(Self {
            bed: block(3.4, 0.22, 10.1)?,
            rail: block(0.09, 0.15, 10.04)?,
            ground: block(120., 0.1, 10.5)?,
            platform: block(4., 1.2, 45.)?,
            body: block(car.width, car.height, car.length)?,
            windows: block(car.width + 0.02, 1., car.length + 0.02)?,
            marker: block(0.18, 3., 0.18)?,
            signal: block(0.6, 0.6, 0.25)?,
        })
    }
}

pub struct Viewpoint<'a> {
    pub ui: &'a crate::overlay::State,
    pub automatic: bool,
    pub zoom: f64,
    pub panel: Option<&'a [i32]>,
    pub controls: openbve_sim::Controls,
    pub world: &'a World<'a>,
    pub id: TrainId,
    pub eye: Pose,
    pub mode: Camera,
    pub alpha: f64,
    pub timetable: bool,
    pub wiper_speed: u8,
}
pub trait Display {
    fn vendor_presents(&self) -> u32 {
        0
    }
    fn begin_simulation(&self) -> Result<()> {
        Ok(())
    }
    fn reposition(&mut self);
    fn coverage(&self) -> Option<PageCoverage>;
    fn cab_draws(&self) -> &[crate::assets::CabGlyph];
    fn pump(&mut self, t: &Train) -> Result<f64>;
    fn loading(&mut self, t: &Train, window: std::sync::Arc<winit::window::Window>)
    -> Result<bool>;
    fn draw(&mut self, view: Viewpoint<'_>, hud: &View, output: Output) -> Result<Vec<u32>>;
}
mod stream;
pub use stream::*;
#[derive(Clone)]
pub struct Sources {
    pub temporal: openbve_rhi::TemporalOptions,
    pub viewing: crate::assets::ViewingDistance,
    pub sounds: std::sync::Arc<crate::assets::LoadReport>,
    pub ui_scale: crate::ui::ScaleChoice,
    pub budget: u64,
    pub page_target: u64,
    pub live_panel: bool,
    pub route: Option<std::path::PathBuf>,
    pub train: Option<std::path::PathBuf>,
    pub consist: Option<openbve_formats::train::Consist>,
}
pub struct Resident<D: AccelerationDevice> {
    center: f64,
    exterior: bool,
    assets: crate::assets::Playback,
    models: Models,
    page: RoutePage<'static, D>,
}
pub struct Graphics<'a, D: AccelerationDevice + DesktopDevice> {
    pub presenter: Option<D::Swapchain>,
    pub progress: Option<crate::launcher::Screen<D>>,
    pub renderer: LitRenderer<D>,
    pub sources: Sources,
    pub resident: Option<Resident<D>>,
    pub device: &'a D,
    pub route: std::sync::Arc<Route>,
    pub streaming: Streaming<D>,
    pub overlay: crate::overlay::Overlay,
    pub extent: [u32; 2],
    pub previous: Vec<Pose>,
    pub cab_draws: Vec<crate::assets::CabGlyph>,
}
impl<D: AccelerationDevice + DesktopDevice> Display for Graphics<'_, D> {
    fn vendor_presents(&self) -> u32 {
        self.device.vendor_presents()
    }
    fn begin_simulation(&self) -> Result<()> {
        Ok(self.device.begin_simulation()?)
    }
    fn coverage(&self) -> Option<PageCoverage> {
        self.sources.route.as_ref()?;
        Some(PageCoverage {
            center: self.resident.as_ref()?.center,
            viewing: self.sources.viewing.metres(),
        })
    }
    fn cab_draws(&self) -> &[crate::assets::CabGlyph] {
        &self.cab_draws
    }
    fn reposition(&mut self) {
        self.previous.clear();
        self.overlay.reposition();
        self.renderer.reset();
        self.streaming = Default::default();
        self.resident = None;
    }
    fn pump(&mut self, t: &Train) -> Result<f64> {
        self.stream_frame(t, false)?;
        Ok(self.resident.as_ref().context("no scene page")?.center)
    }
    fn loading(
        &mut self,
        t: &Train,
        window: std::sync::Arc<winit::window::Window>,
    ) -> Result<bool> {
        if self.preload(t)? {
            // Loading is a plain UI swapchain. Release it before creating the
            // vendor proxy for this HWND on the first driving frame.
            if self.sources.temporal.enabled() {
                self.presenter = None;
            }
            self.progress = None;
            return Ok(true);
        }
        let size = window.inner_size();
        let extent = [size.width, size.height];
        if extent.contains(&0) {
            return Ok(false);
        }
        let pct = i32::from(self.loading_progress());
        if self.progress.is_none() {
            self.progress = Some(crate::launcher::Screen::new()?);
        }
        let screen = self.progress.as_mut().context("loading screen")?;
        let ui = &mut screen.ui;
        ui.begin(extent);
        ui.scale = self
            .sources
            .ui_scale
            .resolve(window.scale_factor())
            .fit(extent, [480, 270]);
        let [w, h] = ui.scale.extent(extent);
        // LibRender2/Loading/Loading.cs 94-184. Fit the backdrop, place the
        // program logo at the golden section and reserve a 24 px side margin.
        ui.rect([0, 0, w, h], 0);
        let art = crate::ui::asset().join("In-game");
        if let Some(s) = ui.bitmap(&art.join("loadingbkg_0.png")) {
            let ratio = (w as f32 / s.width as f32).min(h as f32 / s.height as f32);
            let width = (s.width as f32 * ratio) as i32;
            ui.sprite(
                [(w - width) / 2, 0, width, (s.height as f32 * ratio) as i32],
                s,
                u32::MAX,
            );
        }
        let logo = if w >= 2048 {
            512
        } else if w >= 1024 {
            256
        } else {
            128
        };
        ui.brand(
            (w - logo) / 2,
            (f64::from(h) * 0.381966) as i32 - logo / 2,
            logo,
        );
        let blank = (h - h / 2) / 3;
        let top = h - blank;
        ui.rect([23, top - 1, w - 46, 22], 0xffffff);
        ui.rect([24, top, (w - 48) * pct / 100, 20], 0xffa500);
        for (y, text, color) in [
            (
                h / 2 + blank - 16,
                crate::MODERNBVE_VERSION_DISPLAY.to_owned(),
                0xffffff,
            ),
            (top - 22, "Loading route and train...".to_string(), 0xffffff),
            (top, format!("{pct}%"), 0),
            (top + 24, "Esc   Cancel".to_string(), 0xffffff),
        ] {
            let width = ui.width(&text, 16, false);
            ui.text((w - width) / 2, y, &text, 16, false, color);
        }
        let buf = screen.upload(self.device)?;
        if self.presenter.is_none() {
            self.presenter = Some(self.device.create_swapchain(
                openbve_rhi::WindowHandle::new(window.clone())?,
                crate::desktop::FRAGMENT,
            )?);
        }
        window.pre_present_notify();
        self.device.present(
            self.presenter.as_mut().context("loading swapchain")?,
            buf,
            extent,
        )?;
        Ok(false)
    }
    fn draw(&mut self, view: Viewpoint<'_>, hud: &View, output: Output) -> Result<Vec<u32>> {
        if matches!(output, Output::Window { .. }) {
            self.device.begin_render()?;
        }
        if let Output::Window { extent, .. } = &output
            && self.extent != *extent
        {
            self.extent = *extent;
            eprintln!("Native scene {}x{}", extent[0], extent[1]);
        }
        self.cab_draws.clear();
        // Standalone snapshots can be separated by minutes of simulation.
        // Never reproject the previous snapshot onto changed cab glyphs.
        if matches!(output, Output::Capture) {
            self.renderer.reset();
            self.previous.clear();
        }
        let t = view.world.train(view.id).context("missing train")?;
        let z = t.position();
        let exterior = view.mode != Camera::Cab;
        self.stream_frame(t, exterior)?;
        let r = self.route.as_ref();
        let resident = self.resident.as_mut().context("missing scenery page")?;
        let m = &resident.models;
        let inputs = resident.assets.inputs(&view, t, r);
        let temporal = self.sources.temporal;
        self.renderer
            .set_ray_reconstruction(temporal.ray_reconstruction())?;
        let render_extent = temporal.render_extent(self.extent);
        let fov = 45f64.to_radians() / view.zoom;
        let camera = openbve_render::Camera {
            eye: view.eye,
            extent: render_extent,
            projection: perspective_lh(
                Radians64(fov),
                f64::from(self.extent[0]) / f64::from(self.extent[1]),
                0.15,
                self.sources.viewing.far_plane(),
                DepthMode::ReverseZ,
            )?,
        };
        let sun = inputs
            .light
            .direction
            .map(|v| v.as_vec3())
            .unwrap_or(Vec3::new(0.2236068, 0.8660254, -0.4472136));
        let volume = self.renderer.ray_volume(camera, sun);
        let mut draws = resident.assets.scenery_in(&inputs, volume.as_ref())?;
        draws.extend(resident.assets.background(view.eye));
        self.renderer.set_route_lighting(inputs.light);
        let mut cars = Vec::new();
        let mut panel_inputs = inputs;
        let mut add = |meshlet, placement, color| {
            draws.push(Draw {
                meshlet,
                placement,
                color,
                surface: Surface::Opaque,
                mip: None,
                material: None,
            })
        };
        if !r
            .settings
            .structures
            .keys()
            .any(|(kind, _, _)| kind == "rail")
        {
            let distance = self.sources.viewing.metres();
            for i in -5..=(distance / 10.).ceil() as i32 {
                let base = pose(r, ((z / 10.).floor() + f64::from(i)) * 10.)?;
                let at = |x, y| Placement::Fixed(offset(base, DVec3::new(x, y, 0.)));
                add(&m.ground, at(0., -0.42), [98, 137, 86, 255]);
                add(&m.bed, at(0., -0.22), [127, 116, 108, 255]);
                let half = r.track.gauge().0 * 0.5;
                for x in [-half, half] {
                    add(&m.rail, at(x, -0.055), [207, 213, 220, 255]);
                }
                add(&m.marker, at(-2.6, 1.35), [224, 212, 181, 255]);
            }
            for station in &r.stations {
                for stop in &station.stops {
                    if (stop.position.0 - z).abs() > distance {
                        continue;
                    }
                    let base = pose(r, stop.position.0)?;
                    for (side, x) in [(Side::Left, -1.), (Side::Right, 1.)] {
                        if station.doors == side || station.doors == Side::Both {
                            add(
                                &m.platform,
                                Placement::Fixed(offset(base, DVec3::new(3.7 * x, 0.45, -17.))),
                                [211, 197, 166, 255],
                            );
                        }
                    }
                    add(
                        &m.marker,
                        Placement::Fixed(offset(base, DVec3::new(1.56, 1.45, 0.))),
                        [253, 172, 33, 255],
                    );
                }
            }
            for (s, sig) in r.sections.iter().zip(view.world.signals()) {
                if (s.position.0 - z).abs() > distance {
                    continue;
                }
                let base = pose(r, s.position.0)?;
                add(
                    &m.marker,
                    Placement::Fixed(offset(base, DVec3::new(2.3, 1.35, 0.))),
                    [55, 58, 64, 255],
                );
                add(
                    &m.signal,
                    Placement::Fixed(offset(base, DVec3::new(2.3, 3., 0.))),
                    if sig.aspect_for(view.id) == 0 {
                        [255, 35, 20, 255]
                    } else {
                        [25, 255, 150, 255]
                    },
                );
            }
        }
        let car = t.specification().car;
        for i in 0..t.cars().len() {
            let state = t
                .render(CarIndex(i), view.alpha)
                .context("missing car pose")?;
            let base = pose(r, state.position.0)?;
            let prev = self.previous.get(i).copied().unwrap_or(base);
            if let Some(old) = self.previous.get_mut(i) {
                *old = base;
            } else {
                self.previous.push(base);
            }
            if view.mode == Camera::Cab {
                if i == t.specification().cab.car.0 {
                    let ctx = inputs.car(r, state.position.0 + t.cars()[i].axle_offsets()[1], base);
                    panel_inputs = ctx;
                    cars.extend(resident.assets.cab(
                        &ctx,
                        base,
                        prev,
                        matches!(output, Output::Capture).then_some(&mut self.cab_draws),
                    )?);
                }
                continue;
            }
            let moving = |y| Placement::Moving {
                current: offset(base, DVec3::Y * y),
                previous: offset(prev, DVec3::Y * y),
            };
            let car_inputs = inputs.car(r, state.position.0 + t.cars()[i].axle_offsets()[1], base);
            if let Some(parts) = resident.assets.car(i, base, prev, &car_inputs)? {
                cars.extend(parts);
            } else {
                add(&m.body, moving(car.height * 0.5), [222, 229, 238, 255]);
                add(&m.windows, moving(car.height * 0.66), [28, 74, 104, 255]);
            }
        }
        draws.extend(cars);
        let roughness: Vec<_> = draws
            .iter()
            .map(|d| d.material.map_or(1., |m| m.roughness))
            .collect();
        let scene = Scene {
            draws: &draws,
            runs: &[],
            mips: &[],
            roughness: &roughness,
            sun,
            probes: &[],
        };
        let composite = match &output {
            Output::Window {
                extent, fps, dpi, ..
            } => Some((*extent, *fps, *dpi)),
            Output::Capture => Some((self.extent, None, 1.)),
            Output::Readback => None,
        };
        if let Some((extent, fps, dpi)) = composite {
            anyhow::ensure!(
                extent.iter().all(|x| (1..=16384).contains(x)),
                "invalid window extent"
            );
            let ui = self.overlay.draw(crate::overlay::FrameUi {
                capture: matches!(&output, Output::Capture),
                dpi,
                report: &resident.assets.report,
                extent,
                view: &view,
                hud,
                fps,
                route: r,
                sources: &self.sources,
                inputs: &panel_inputs,
            })?;
            self.renderer.set_ui_atlas(self.device, &ui.pixels)?;
            self.renderer.set_presentation_metadata(ui.batch.finish(
                self.extent,
                ui.pixels.len() as u32,
                0xff24170c,
            ));
        }
        self.renderer.set_output_words(if temporal.enabled() {
            self.extent[0] * self.extent[1]
        } else {
            0
        });
        let frame = self
            .renderer
            .render(self.device, camera, &mut resident.page, scene)?;
        if let Output::Window { handle, extent, .. } = output {
            if self.presenter.is_none() {
                self.presenter = Some(if temporal.enabled() {
                    self.device
                        .create_temporal_chain(handle, crate::desktop::FRAGMENT, temporal)?
                } else {
                    self.device
                        .create_swapchain(handle, crate::desktop::FRAGMENT)?
                });
            }
            if temporal.enabled() {
                let (color, depth, jitter) = frame.temporal_input();
                let params = openbve_rhi::TemporalFrame {
                    input: render_extent,
                    display: extent,
                    color: if temporal.reconstruction == openbve_rhi::Reconstruction::Native {
                        frame.color
                    } else {
                        color
                    },
                    depth,
                    motion: frame.motion,
                    output: frame.output,
                    jitter,
                    near: 0.15,
                    far: self.sources.viewing.far_plane() as f32,
                    fov: fov as f32,
                    eye: view.eye.position.0.as_vec3().to_array(),
                    forward: view.eye.orientation.direction.as_vec3().to_array(),
                    up: view.eye.orientation.up.as_vec3().to_array(),
                    reset: u32::from(frame.temporal_reset()),
                };
                self.device.reconstruct(
                    self.presenter.as_mut().context("missing presenter")?,
                    &frame.buffer,
                    &params,
                )?;
            }
            self.device.present(
                self.presenter.as_mut().context("missing presenter")?,
                &frame.buffer,
                extent,
            )?;
            return Ok(Vec::new());
        }
        if matches!(output, Output::Capture) {
            return Ok(
                crate::ui::capture(self.device, &frame.buffer, self.extent, frame.color)?
                    .into_iter()
                    .map(|p| {
                        let [r, g, b, _] = p.to_le_bytes();
                        u32::from_be_bytes([0, r, g, b])
                    })
                    .collect(),
            );
        }
        let buf = frame.read(self.device)?;
        Ok(buf
            .rgba
            .into_iter()
            .map(|[r, g, b, a]| {
                if a == 0 {
                    0x94c5ed
                } else {
                    u32::from_be_bytes([0, r, g, b])
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cab_follows_driver_and_track_camera_stays_put() -> Result<()> {
        let r = crate::demo_route()?;
        let dat = crate::demo_train()?;
        let a = Train::new(dat.clone(), 10., 0.)?;
        let b = Train::new(dat, 80., 0.)?;
        let at = |t: &Train, c| eye(&r, t, c, 50., 1.);
        assert!((at(&a, Camera::Cab)?.position.0 - DVec3::new(0., 2.2, 9.)).length() < 1e-6);
        assert_eq!(
            at(&a, Camera::Track)?.position,
            at(&b, Camera::Track)?.position
        );
        assert_ne!(
            at(&a, Camera::Exterior)?.position,
            at(&b, Camera::Exterior)?.position
        );
        Ok(())
    }
}
