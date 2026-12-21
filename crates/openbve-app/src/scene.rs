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
use openbve_math::{
    DepthMode, Orientation64, Radians64, TrackDistance, perspective_lh, pivot_axles, rotate,
};
use openbve_render::{
    Draw, Placement, Pose, Surface,
    geometry::{MeshAtlas, Meshlet},
    lighting::{LitRenderer, RoutePage, Scene},
};
use openbve_rhi::AccelerationDevice;
use openbve_sim::{RenderState, Train, TrainId, World};

fn pose(route: &Route, z: f64) -> Result<Pose> {
    track_pose(&route.track, z)
}
fn track_pose(track: &openbve_math::Track, z: f64) -> Result<Pose> {
    let (position, orientation) = track.follow(TrackDistance(z), false)?.banked_pose();
    Ok(Pose {
        position,
        orientation,
    })
}
fn offset(mut pose: Pose, local: DVec3) -> Pose {
    pose.position.0 += pose.orientation.transform_vector(local);
    pose
}

// CarBase.UpdateTopplingCantAndSpring and UpdateObjects. Sample displacement
// before rolling the entire chord once, about the lower rail. The car and
// driver's anchor share this frame even when the axle overhangs differ.
fn remember(previous: &mut Vec<Pose>, index: usize, pose: Pose, reset: bool) -> Pose {
    if previous.len() <= index {
        previous.resize(index + 1, pose);
    }
    let old = std::mem::replace(&mut previous[index], pose);
    if reset { pose } else { old }
}

pub(crate) fn car_pose(
    world: &World<'_>,
    state: RenderState,
    axles: [f64; 2],
    interior: bool,
    inaccuracies: bool,
) -> Result<Pose> {
    let z = state.position.0;
    let rear = world
        .track_at(z + axles[0])
        .follow(TrackDistance(z + axles[0]), inaccuracies)?;
    let front = world
        .track_at(z + axles[1])
        .follow(TrackDistance(z + axles[1]), inaccuracies)?;
    let Some(frame) =
        Orientation64::from_direction_up(front.position.0 - rear.position.0, DVec3::Y)
    else {
        return track_pose(world.track_at(z), z);
    };
    let (midpoint, mut orientation) = pivot_axles(
        openbve_math::WorldPos64((front.position.0 + rear.position.0) * 0.5),
        frame,
        front.gauge,
        front.cant,
        rear.cant,
        Radians64(state.suspension_roll),
    );
    if interior && state.pitch != 0. {
        let pitch = Radians64(state.pitch);
        orientation.direction = rotate(orientation.direction, orientation.side, pitch);
        orientation.up = rotate(orientation.up, orientation.side, pitch);
    }
    Ok(Pose {
        position: openbve_math::WorldPos64(
            midpoint.0 - orientation.direction * ((axles[0] + axles[1]) * 0.5),
        ),
        orientation,
    })
}

/// Isolate track irregularity from nominal grade, curvature, cant and
/// acceleration using the same pair of axle locations for both frames.
pub fn trace_motion(
    world: &World<'_>,
    t: &Train,
    tick: u64,
    animated: bool,
    eye: Pose,
) -> Result<()> {
    let index = t.specification().cab.car;
    let state = t.render(index, 1.).context("missing driver")?;
    let axles = t.cars()[index.0].axle_offsets();
    let ideal = car_pose(world, state, axles, true, false)?;
    let actual = car_pose(world, state, axles, true, true)?;
    let shift = actual.position.0 - ideal.position.0;
    let f = ideal.orientation;
    let d = actual.orientation.direction;
    let body = if animated {
        t.driver_motion(1.)
    } else {
        Default::default()
    };
    eprintln!(
        "CabMotion tick={tick} z_m={:.3} speed_kmh={:.3} animated={animated} lateral_mm={:.4} heave_mm={:.4} yaw_mrad={:.5} pitch_mrad={:.5} roll_mrad={:.5} car_pitch_mrad={:.5} suspension_roll_mrad={:.5} driver_pitch_mrad={:.5} driver_roll_mrad={:.5} eye_m={:.6},{:.6},{:.6}",
        t.position(),
        t.speed() * 3.6,
        shift.dot(f.side) * 1000.,
        shift.dot(f.up) * 1000.,
        d.dot(f.side).atan2(d.dot(f.direction)) * 1000.,
        d.dot(f.up).atan2(d.dot(f.direction)) * 1000.,
        actual
            .orientation
            .up
            .dot(f.side)
            .atan2(actual.orientation.up.dot(f.up))
            * 1000.,
        state.pitch * 1000.,
        state.suspension_roll * 1000.,
        body.pitch * 1000.,
        body.roll * 1000.,
        eye.position.0.x,
        eye.position.0.y,
        eye.position.0.z
    );
    Ok(())
}

pub fn eye(
    world: &World<'_>,
    t: &Train,
    camera: Camera,
    car: usize,
    anchor: f64,
    alpha: f64,
) -> Result<Pose> {
    let cab = t.specification().cab;
    match camera {
        Camera::Track => track_pose(world.track_at(anchor), anchor),
        Camera::Cab | Camera::Exterior => {
            // CarBase.GetAnchor uses the axle midpoint plus the driver's local coordinates.
            let car = if camera == Camera::Cab {
                cab.car.0
            } else {
                car
            };
            let state = t
                .render(CarIndex(car), alpha)
                .context("missing camera car")?;
            let axles = t.cars()[car].axle_offsets();
            let base = car_pose(world, state, axles, camera == Camera::Cab, true)?;
            Ok(offset(
                base,
                cab.position + DVec3::Z * (0.5 * (axles[0] + axles[1])),
            ))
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
    underframe: Meshlet,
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
            // Train.OpenBve/Plugin.cs scales Compatibility/exterior.csv
            // to the car dimensions when a train supplies no usable body.
            body: block(car.width, 0.7 * car.height, car.length)?,
            underframe: block(0.8 * car.width, 0.3 * car.height, 0.9 * car.length)?,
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
    pub track_anchor: Option<f64>,
    pub alpha: f64,
    pub timetable: bool,
    pub wiper_speed: u8,
    pub cab_car: usize,
    pub panel_transform: [f64; 3],
}
// A low-memory adapter can only fit one section. Keep its matching
// camera until the replacement textures, meshes and BLAS are all ready.
fn resident_camera(requested: Camera, single_view: Option<bool>) -> Camera {
    match single_view {
        Some(false) => Camera::Cab,
        Some(true) if requested == Camera::Cab => Camera::Exterior,
        _ => requested,
    }
}

/// Route.CsvRw/Namespaces/NonTrack/Route.cs:196-218 resolves Route.LoadingScreen
/// relative to the route file's directory, including parent-directory paths.
fn resolve_loading_screen(
    route_path: Option<&std::path::Path>,
    loading_screen: &str,
) -> Option<std::path::PathBuf> {
    let name = loading_screen.trim();
    if name.is_empty() {
        return None;
    }
    let folder = route_path?.parent()?;
    let resolved = openbve_formats::vfs::combine_file(folder, name).ok()?;
    resolved.0.is_file().then_some(resolved.0)
}

pub mod inspect;
pub trait Display {
    fn state(&self) -> serde_json::Value;
    fn inspector(&mut self) -> &mut inspect::Inspector;
    fn configure(&mut self, settings: inspect::Settings) -> Result<()>;
    fn update_options(&mut self, c: &crate::Config) -> Result<String>;
    fn speakers(&self) -> Option<&std::sync::Arc<[crate::sound::world::Placement]>> {
        None
    }
    fn has_animated_cab(&self) -> bool;
    fn panel(&self) -> Option<&openbve_formats::cab::Panel>;
    fn driver_view(&self) -> Option<&openbve_formats::train::DriverView>;
    fn interior(&self, source: usize) -> Option<&openbve_formats::train::DriverView>;
    fn prepare_view(
        &mut self,
        t: &Train,
        requested: Camera,
        anchor: f64,
        speed_factor: f64,
        output: &Output,
    ) -> Result<Camera>;
    fn profile_frame(&self, _frame: u64) -> Result<Option<(u64, openbve_rhi::profile::Times)>> {
        Ok(None)
    }
    fn vendor_presents(&self) -> u32 {
        0
    }
    /// Adapter residency and engine-owned GPU allocations.
    fn memory(&self) -> Option<openbve_rhi::MemoryReport> {
        None
    }
    fn pipeline_cache_stats(&self) -> openbve_rhi::PipelineCacheStats {
        Default::default()
    }
    fn rebar_stats(&self) -> openbve_rhi::RebarStats {
        Default::default()
    }
    fn recover_temporal(&mut self, _error: &anyhow::Error) -> bool {
        false
    }
    fn begin_simulation(&self) -> Result<()> {
        Ok(())
    }
    fn reposition(&mut self);
    fn reposition_for(&mut self, _z: f64) {
        self.reposition();
    }
    fn ensure_camera_page(&mut self, z: f64, exterior: bool) -> bool {
        let Some(active) = self.coverage() else {
            return true;
        };
        if active.outside(z) {
            if self.incoming_covers(z, exterior) {
                return false;
            }
            self.reposition();
            return true;
        }
        false
    }
    fn coverage(&self) -> Option<PageCoverage>;
    fn incoming_covers(&self, _z: f64, _exterior: bool) -> bool {
        false
    }
    fn cab_draws(&self) -> &[crate::assets::CabGlyph];
    fn pump(&mut self, t: &Train) -> Result<f64>;
    fn loading(
        &mut self,
        t: &Train,
        camera: Camera,
        anchor: Option<f64>,
        window: std::sync::Arc<winit::window::Window>,
    ) -> Result<bool>;
    fn draw(&mut self, view: Viewpoint<'_>, hud: &View, output: Output) -> Result<Vec<u32>>;
}
mod stream;
pub use stream::*;
#[derive(Clone)]
pub struct Sources {
    pub bc7: bool,
    pub legacy_lighting: bool,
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
    single_view: Option<bool>,
    assets: crate::assets::Playback,
    models: Models,
    page: RoutePage<'static, D>,
}
/// One off-screen GPU page kept within the existing two-page VRAM budget so
/// distant F3/F4 look-aways and station jumps can snap back in <1 ms.
pub struct Standby<D: AccelerationDevice> {
    page: Resident<D>,
    materials: openbve_render::ParkedMaterials<D>,
}
#[derive(Default)]
pub struct EnvRuntimeState {
    route_env: Option<crate::env_config::RouteEnvEntry>,
    sky_cut: f32,
    last_time: Option<f64>,
    scenery_appear: std::collections::HashMap<u64, f64>,
    seeded: bool,
    wiper: openbve_sim::windscreen::WiperSweepState,
}

impl EnvRuntimeState {
    pub fn reset_cut(&mut self) {
        self.last_time = None;
        self.scenery_appear.clear();
        self.seeded = false;
    }

    fn route_entry(
        &mut self,
        route_path: Option<&std::path::Path>,
    ) -> crate::env_config::RouteEnvEntry {
        if let Some(entry) = &self.route_env {
            return entry.clone();
        }
        let entry = match route_path {
            Some(path) => {
                crate::env_config::RouteEnvironmentStore::load_default().get_or_default(path)
            }
            None => crate::env_config::RouteEnvEntry::default(),
        };
        self.route_env = Some(entry.clone());
        entry
    }
}

pub struct Graphics<'a, D: AccelerationDevice + DesktopDevice> {
    pub inspector: inspect::Inspector,
    pub presenter: Option<D::Swapchain>,
    pub progress: Option<crate::launcher::Screen<D>>,
    pub renderer: LitRenderer<D>,
    pub sources: Sources,
    pub resident: Option<Resident<D>>,
    pub standby: Option<Standby<D>>,
    pub device: &'a D,
    pub route: std::sync::Arc<Route>,
    pub streaming: Streaming<D>,
    pub overlay: crate::overlay::Overlay,
    pub extent: [u32; 2],
    pub last_camera: Option<Camera>,
    pub previous: Vec<Pose>,
    pub cab_draws: Vec<crate::assets::CabGlyph>,
    pub env_state: EnvRuntimeState,
}
impl<D: AccelerationDevice + DesktopDevice> Display for Graphics<'_, D> {
    fn state(&self) -> serde_json::Value {
        self.render_state()
    }
    fn inspector(&mut self) -> &mut inspect::Inspector {
        &mut self.inspector
    }
    fn update_options(&mut self, c: &crate::Config) -> Result<String> {
        self.apply_options(c)
    }
    fn configure(&mut self, settings: inspect::Settings) -> Result<()> {
        self.apply(settings)
    }
    fn speakers(&self) -> Option<&std::sync::Arc<[crate::sound::world::Placement]>> {
        self.resident.as_ref().map(|r| &r.assets.speakers)
    }
    fn panel(&self) -> Option<&openbve_formats::cab::Panel> {
        self.overlay.instruments.panel()
    }
    fn driver_view(&self) -> Option<&openbve_formats::train::DriverView> {
        self.sources.consist.as_ref().map(|c| &c.driver_view)
    }
    fn interior(&self, source: usize) -> Option<&openbve_formats::train::DriverView> {
        if !self.resident.as_ref()?.assets.interior_loaded(source) {
            return None;
        }
        self.sources
            .consist
            .as_ref()?
            .cars
            .get(source)?
            .interior
            .as_ref()
    }
    fn has_animated_cab(&self) -> bool {
        self.resident
            .as_ref()
            .is_some_and(|r| r.assets.has_animated_cab())
    }
    fn profile_frame(&self, frame: u64) -> Result<Option<(u64, openbve_rhi::profile::Times)>> {
        Ok(self.device.profile_frame(frame)?)
    }
    fn vendor_presents(&self) -> u32 {
        self.device.vendor_presents()
    }
    fn memory(&self) -> Option<openbve_rhi::MemoryReport> {
        self.device.memory_report()
    }
    fn pipeline_cache_stats(&self) -> openbve_rhi::PipelineCacheStats {
        self.device.pipeline_cache_stats()
    }
    fn rebar_stats(&self) -> openbve_rhi::RebarStats {
        self.device.rebar_stats()
    }
    fn recover_temporal(&mut self, error: &anyhow::Error) -> bool {
        if !self.sources.temporal.enabled() || !error.to_string().contains("temporal") {
            return false;
        }
        self.presenter = None;
        let _ = self.device.switch_temporal(Default::default());
        self.sources.temporal = Default::default();
        self.inspector.settings.render.disable_taa = false;
        self.renderer.reset();
        true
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
    fn incoming_covers(&self, z: f64, exterior: bool) -> bool {
        Graphics::incoming_covers(self, z, exterior)
    }
    fn cab_draws(&self) -> &[crate::assets::CabGlyph] {
        &self.cab_draws
    }
    fn reposition(&mut self) {
        // The swapchain belongs to the window. A hard reset (such as a graphics
        // setting change) releases both active and standby GPU pages while
        // keeping the session's decoded CPU source cache (ExteriorCache, meshes, images).
        self.last_camera = None;
        self.previous.clear();
        self.env_state.reset_cut();
        self.overlay.reposition();
        self.standby = None;
        self.renderer.release_page();
        self.streaming.reposition();
        self.resident = None;
    }
    fn reposition_for(&mut self, z: f64) {
        if self
            .resident
            .as_ref()
            .is_some_and(|active| self.page_covers(active, z, false))
        {
            self.last_camera = None;
            self.previous.clear();
            self.overlay.reposition();
            self.renderer.reset();
            self.streaming.cancel_in_flight();
            if let Some(resident) = &mut self.resident {
                resident.assets.reset_for_jump();
            }
            return;
        }
        if self.try_swap_standby(z, false, true) {
            return;
        }
        self.park_and_reposition(true);
    }
    fn ensure_camera_page(&mut self, z: f64, exterior: bool) -> bool {
        if self.sources.route.is_none() {
            return self.resident.is_none();
        }
        let viewing = self.sources.viewing.metres();
        if let Some(active) = &self.resident {
            let coverage = PageCoverage {
                center: active.center,
                viewing,
            };
            if !coverage.outside(z) {
                return false;
            }
            if self.incoming_covers(z, exterior) {
                return false;
            }
            if self.try_swap_standby(z, exterior, false) {
                return false;
            }
            self.park_and_reposition(false);
            return true;
        }
        if self.try_swap_standby(z, exterior, false) {
            return false;
        }
        true
    }
    fn pump(&mut self, t: &Train) -> Result<f64> {
        self.stream_frame(t, false, None, false, 1.)?;
        Ok(self.resident.as_ref().context("no scene page")?.center)
    }
    fn loading(
        &mut self,
        t: &Train,
        camera: Camera,
        anchor: Option<f64>,
        window: std::sync::Arc<winit::window::Window>,
    ) -> Result<bool> {
        if self.preload(t, camera != Camera::Cab, anchor)? {
            // Loading is a plain UI swapchain. Release it before creating the
            // vendor proxy for this HWND on the first driving frame.
            if self.sources.temporal.enabled() && self.progress.is_some() {
                self.presenter = None;
            }
            self.progress = None;
            return Ok(true);
        }
        if self.sources.temporal.enabled() && self.presenter.is_some() && self.progress.is_none() {
            // Keep the last completed frame during the gate. The proxy needs
            // reconstruction inputs which the UI-only pass cannot provide.
            return Ok(false);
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
        // LibRender2/Loading/Loading.cs 94-184. Fit the backdrop, hide the
        // default program logo when the route supplies a custom loading image,
        // and reserve a 24 px side margin for the progress bar.
        ui.rect([0, 0, w, h], 0);
        let custom_backdrop = resolve_loading_screen(
            self.sources.route.as_deref(),
            &self.route.settings.loading_screen,
        )
        .and_then(|path| ui.bitmap(&path));
        let has_custom = custom_backdrop.is_some();
        let art = crate::ui::asset().join("In-game");
        let backdrop = custom_backdrop.or_else(|| ui.bitmap(&art.join("loadingbkg_0.png")));
        if let Some(s) = backdrop {
            let ratio = (w as f32 / s.width as f32).min(h as f32 / s.height as f32);
            let width = (s.width as f32 * ratio) as i32;
            ui.sprite(
                [(w - width) / 2, 0, width, (s.height as f32 * ratio) as i32],
                s,
                u32::MAX,
            );
        }
        if !has_custom {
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
        }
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
    fn prepare_view(
        &mut self,
        t: &Train,
        requested: Camera,
        anchor: f64,
        speed_factor: f64,
        output: &Output,
    ) -> Result<Camera> {
        let interactive = matches!(output, Output::Window { .. });
        if interactive {
            self.device.begin_render()?;
        }
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Upload);
        self.stream_frame(
            t,
            requested != Camera::Cab,
            (requested == Camera::Track).then_some(anchor),
            interactive,
            speed_factor,
        )?;
        let mode = resident_camera(
            requested,
            self.resident
                .as_ref()
                .context("missing scenery page")?
                .single_view,
        );
        // Disoccluded cab instruments and car sides have no usable history
        // from the other camera. Reset only on an actual change of section.
        if self
            .last_camera
            .replace(mode)
            .is_some_and(|old| old != mode)
        {
            self.renderer.reset();
            self.previous.clear();
        }
        Ok(mode)
    }
    fn draw(&mut self, view: Viewpoint<'_>, hud: &View, output: Output) -> Result<Vec<u32>> {
        if let Output::Window { extent, .. } = &output
            && self.extent != *extent
        {
            self.extent = *extent;
            eprintln!("Native scene {}x{}", extent[0], extent[1]);
        }
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Visibility);
        self.cab_draws.clear();
        // Standalone snapshots can be separated by minutes of simulation.
        // Never reproject the previous snapshot onto changed cab glyphs.
        if matches!(output, Output::Capture) {
            self.renderer.reset();
            self.previous.clear();
            self.env_state.reset_cut();
        }
        let t = view.world.train(view.id).context("missing train")?;
        let z = view.track_anchor.unwrap_or_else(|| t.position());
        let exterior = view.mode != Camera::Cab;
        let r = self.route.as_ref();
        let resident = self.resident.as_mut().context("missing scenery page")?;
        view.ui
            .record_load(&self.sources, &resident.assets.report, r);
        let m = &resident.models;
        let mut inputs = resident.assets.inputs(&view, t, r);
        let env_cfg = self.inspector.settings;
        let classic_mode = env_cfg.mode == "classic";
        let weather_params = env_cfg.weather.params(inputs.weather[0]);
        if !classic_mode && env_cfg.weather != openbve_render::lighting::WeatherStage::RouteDefault
        {
            inputs.weather[0] = (weather_params.rain_intensity * 100.0).round() as i32;
        }
        let now_sim = view.world.time();
        let dt_sim = self
            .env_state
            .last_time
            .map(|prev| now_sim - prev)
            .filter(|d| (0.0..=2.0).contains(d))
            .unwrap_or(0.0) as f32;
        self.env_state.last_time = Some(now_sim);
        let fresh_section_early = self.previous.is_empty();
        let external_blade = self.overlay.instruments.wiper_position();
        let outdoor_rain = weather_params.rain_intensity * (1.0 - self.env_state.sky_cut);
        if fresh_section_early {
            self.env_state.wiper.reset(outdoor_rain);
        } else {
            self.env_state
                .wiper
                .update(dt_sim, outdoor_rain, view.wiper_speed, external_blade);
        }
        inputs.wiper_position_fallback = Some(self.env_state.wiper.blade_position());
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
                f64::from(self.inspector.near),
                self.sources.viewing.far_plane(),
                DepthMode::ReverseZ,
            )?,
        };
        let dpi = match &output {
            Output::Window { dpi, .. } => *dpi,
            _ => 1.,
        };
        let mut settings = self.inspector.begin(camera, self.extent, dpi, temporal);
        // LibRender2/MotionBlur/MotionBlur.cs blends the preceding screen
        // at fixed screen coordinates, separately from TAA reprojection.
        if let Output::Window {
            fps: Some(rate), ..
        } = &output
            && view.track_anchor.is_none()
        {
            let scale = self.inspector.blur_strength * rate * t.speed().abs().sqrt();
            if scale > 0.001 {
                settings.motion_blur = (-1. / scale).exp() as f32;
            }
        }
        self.renderer.set_diagnostics(settings);
        let route_env = self.env_state.route_entry(self.sources.route.as_deref());
        let ephemeris_heading = if !classic_mode {
            env_cfg
                .heading
                .or_else(|| (!route_env.use_route_light).then_some(route_env.heading_deg))
        } else {
            None
        };
        let (sun, solar_ephemeris, solar_tint, solar_elev_intensity) = if let Some(heading_deg) =
            ephemeris_heading
        {
            let utc = time::OffsetDateTime::now_utc();
            let tz_secs = ((route_env.longitude / 15.0).round() as i64) * 3600;
            let local_date = (utc + time::Duration::seconds(tz_secs)).date();
            let today = openbve_math::SolarDate::new(
                local_date.year(),
                local_date.month() as u8,
                local_date.day(),
            )
            .unwrap_or(openbve_math::SolarDate {
                year: 2026,
                month: 6,
                day: 21,
            });
            let date = env_cfg.sun_date.resolve(today);
            let angles = openbve_math::solar_position(
                date,
                view.world.time(),
                route_env.latitude,
                route_env.longitude,
                None,
            );
            let dir = openbve_math::world_sun_direction(angles, heading_deg);
            let dir = dir.try_normalize().unwrap_or(Vec3::Y);
            let (tint, elev_scale) = openbve_math::solar_tint_and_intensity(angles.elevation_rad);
            (dir, true, tint, elev_scale)
        } else {
            let authored = inputs
                .light
                .direction
                .map(|v| v.as_vec3())
                .unwrap_or(Vec3::new(0.2236068, 0.8660254, -0.4472136));
            (authored, false, Vec3::ONE, 1.0)
        };
        self.renderer
            .set_light_distance(self.sources.viewing.metres() as f32);
        let volume = self.renderer.ray_volume(camera, sun);
        let mut draws = resident.assets.scenery_in(&inputs, volume.as_ref(), z)?;
        self.renderer.set_vehicle_start(draws.len());
        resident.assets.append_traffic(r, &inputs, z, &mut draws)?;
        let scenery_end = draws.len();
        draws.extend(resident.assets.background(view.eye));
        let sky_end = draws.len();
        self.renderer.set_route_lighting(inputs.light);
        self.renderer
            .set_route_fog(r.fog_at(TrackDistance(z), self.sources.viewing.metres()));
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Ui);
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
            // Only the generated demo needs an illustrative marker.
            // Authored routes place heads independently from sections.
            if self.sources.route.is_none() {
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
                        if sig.aspect == 0 {
                            [255, 35, 20, 255]
                        } else {
                            [25, 255, 150, 255]
                        },
                    );
                }
            }
        }
        let car = t.specification().car;
        // CarBase.UpdateCarSectionElement forces the current script state
        // on section changes. After a camera cut or a sparse capture there
        // was no intervening exterior frame to advance the refresh timer.
        let fresh_section = self.previous.is_empty();
        // Detached stock shares the original geometry and must stay in
        // the world lighting pass even when looking through a cab window.
        let mut detached_draws = 0;
        let stock = view
            .world
            .detached(view.id)
            .chain(view.world.interval_trains())
            .map(|(other, controls)| (other, inputs.detached(other, controls), false))
            .chain(std::iter::once((t, inputs, true)));
        for (t, inputs, player) in stock {
            let interior = !exterior && player;
            if interior && view.ui.hide_cab {
                continue;
            }
            for i in 0..t.cars().len() {
                let source = t.cars()[i].source_index().0;
                let definition = self
                    .sources
                    .consist
                    .as_ref()
                    .and_then(|c| c.cars.get(source));
                let visible = definition.is_some_and(|car| car.visible_from_interior);
                let cab = interior && i == view.cab_car && t.has_driver_cab();
                if interior && !cab && !visible {
                    continue;
                }
                let state = t
                    .render(CarIndex(i), view.alpha)
                    .context("missing car pose")?;
                if !player && (state.position.0 - z).abs() > self.sources.viewing.metres() {
                    continue;
                }
                let base = car_pose(
                    view.world,
                    state,
                    t.cars()[i].axle_offsets(),
                    interior,
                    true,
                )?;
                let prev = remember(&mut self.previous, source, base, fresh_section || !player);
                if cab {
                    let ctx = inputs.car(r, state.position.0 + t.cars()[i].axle_offsets()[1], base);
                    panel_inputs = ctx;
                    cars.extend(resident.assets.interior(
                        source,
                        &ctx,
                        base,
                        prev,
                        matches!(output, Output::Capture).then_some(&mut self.cab_draws),
                    )?);
                    if !visible {
                        continue;
                    }
                }
                let moving = |y| Placement::Moving {
                    current: offset(base, DVec3::Y * y),
                    previous: offset(prev, DVec3::Y * y),
                };
                let mut car_inputs =
                    inputs.car(r, state.position.0 + t.cars()[i].axle_offsets()[1], base);
                car_inputs.snapshot = fresh_section;
                if let Some(parts) = resident.assets.car(source, base, prev, &car_inputs)? {
                    cars.extend(parts);
                } else if !interior && resident.single_view != Some(false) {
                    add(&m.underframe, moving(car.height * 0.15), [64, 64, 64, 255]);
                    add(&m.body, moving(car.height * 0.65), [192, 192, 192, 255]);
                }
                if let (Some(model), Some(consist)) = (definition, self.sources.consist.as_ref()) {
                    let first = consist.cars.len() + 3 * source;
                    for (j, bogie) in [&model.front_bogie, &model.rear_bogie]
                        .into_iter()
                        .enumerate()
                    {
                        if bogie.object.is_none() {
                            continue;
                        }
                        let mut truck = state;
                        truck.position.0 += model.body.axles[1 - j];
                        let pose = car_pose(view.world, truck, bogie.axles, false, true)?;
                        let slot = first + j;
                        let old =
                            remember(&mut self.previous, slot, pose, fresh_section || !player);
                        if let Some(parts) = resident.assets.car(slot, pose, old, &car_inputs)? {
                            cars.extend(parts);
                        }
                    }
                    if model.coupler.object.is_some()
                        && let Some(next) = t.render(CarIndex(i + 1), view.alpha)
                    {
                        // Coupler.cs:56-74 uses the two inner axles.
                        let front = state.position.0 + model.body.axles[0];
                        let rear = next.position.0 + t.cars()[i + 1].axle_offsets()[1];
                        let center = (front + rear) * 0.5;
                        let pose = car_pose(
                            view.world,
                            RenderState {
                                position: TrackDistance(center),
                                ..state
                            },
                            [rear - center, front - center],
                            false,
                            true,
                        )?;
                        let old = remember(
                            &mut self.previous,
                            first + 2,
                            pose,
                            fresh_section || !player,
                        );
                        if let Some(parts) =
                            resident.assets.car(first + 2, pose, old, &car_inputs)?
                        {
                            cars.extend(parts);
                        }
                    }
                }
            }
            if !player {
                detached_draws = cars.len();
            }
        }
        let car_start = draws.len() + detached_draws;
        draws.extend(cars);
        // LibRender2/BaseRenderer.cs:1602. Override only the current frame
        // so turning culling back on restores per-face Face2 flags.
        if view.ui.no_culling {
            for material in draws.iter_mut().filter_map(|d| d.material.as_mut()) {
                material.cull_back_face = false;
            }
        }
        let leading = track_pose(view.world.track_at(t.position()), t.position())?;
        let darkness = panel_inputs
            .track_darkness
            .max(inputs.car(r, z, leading).track_darkness);
        let raw_sky_cut = if resident.assets.background_is_dark() {
            1.0f32
        } else {
            let t_cut = ((darkness - 0.55) / 0.30).clamp(0.0, 1.0);
            t_cut * t_cut * (3.0 - 2.0 * t_cut)
        };
        if fresh_section || dt_sim <= 0.0 {
            self.env_state.sky_cut = raw_sky_cut;
        } else {
            let alpha = 1.0 - (-dt_sim / 0.35).exp();
            self.env_state.sky_cut += (raw_sky_cut - self.env_state.sky_cut) * alpha;
        }

        // Smooth ~1.8s far-distance scenery fade-in; Frame 1 / station jumps stay immediately opaque.
        let viewing_m = self.sources.viewing.metres() as f32;
        let mut draw_dissolve = vec![0u8; draws.len()];
        if !classic_mode && env_cfg.far_fade {
            let seed_now = fresh_section || !self.env_state.seeded;
            if seed_now {
                self.env_state.scenery_appear.clear();
                self.env_state.seeded = true;
            }
            let cam_pos = camera.eye.position.0;
            let fade_near_sq = (f64::from(viewing_m) * 0.48).powi(2);
            for (i, d) in draws.iter().take(scenery_end).enumerate() {
                let pos = match d.placement {
                    Placement::Fixed(p) | Placement::Moving { current: p, .. } => p.position.0,
                    _ => continue,
                };
                let key = ((d.meshlet.first_index as u64) << 32)
                    ^ (((pos.x * 2.0).round() as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                    ^ (((pos.z * 2.0).round() as i64 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
                let dist_sq = (pos - cam_pos).length_squared();
                if seed_now || dist_sq < fade_near_sq {
                    self.env_state.scenery_appear.insert(key, now_sim - 10.0);
                } else {
                    let first_seen = *self.env_state.scenery_appear.entry(key).or_insert(now_sim);
                    let age = (now_sim - first_seen).max(0.0);
                    let t_fade = (age / 1.8).clamp(0.0, 1.0);
                    let smooth = t_fade * t_fade * (3.0 - 2.0 * t_fade);
                    draw_dissolve[i] = ((1.0 - smooth) * 255.0).round() as u8;
                }
            }
            if self.env_state.scenery_appear.len() > 65_536 {
                self.env_state
                    .scenery_appear
                    .retain(|_, seen| now_sim - *seen < 120.0);
            }
        }

        self.renderer
            .set_environment(openbve_render::lighting::Environment {
                background: scenery_end..sky_end,
                cab_start: if exterior { draws.len() } else { car_start },
                headlamp: offset(leading, DVec3::new(0., 1.15, 0.25)),
                wetness: weather_params.wetness,
                darkness,
                seconds: now_sim,
            });
        let driver_body = t.driver_motion(view.alpha);
        let car_sway = t
            .render(CarIndex(view.cab_car), view.alpha)
            .map_or(0.0, |s| s.suspension_roll);
        let cab_sway_x = ((driver_body.roll + car_sway) as f32 * 4.5).clamp(-1.0, 1.0);
        self.renderer
            .set_atmosphere(openbve_render::lighting::Atmosphere {
                look: env_cfg.look,
                sky: env_cfg.sky,
                tunnel_sky_cut: env_cfg.tunnel_sky_cut,
                sky_cut: self.env_state.sky_cut,
                solar_ephemeris,
                solar_intensity: (solar_elev_intensity * weather_params.solar_scale)
                    .clamp(0.0, 2.0),
                solar_tint,
                cloud_coverage: weather_params.cloud_coverage,
                atmosphere_haze: weather_params.haze,
                auto_exposure: env_cfg.auto_exposure,
                ev_min: 0.45,
                ev_max: 2.65,
                far_fade: env_cfg.far_fade,
                far_fade_start: viewing_m * 0.84,
                far_fade_end: viewing_m * 1.02,
                sim_time: (now_sim % 86_400.0) as f32,
                dt_seconds: dt_sim,
                rain_intensity: weather_params.rain_intensity,
                wiper_position: self.env_state.wiper.blade_position(),
                train_speed_mps: t.speed() as f32,
                headlight_on: env_cfg.headlight_on,
                headlight_high_beam: env_cfg.headlight_high_beam,
                wiper_freshness: 1.0 - self.env_state.wiper.average_wetness(),
                in_3d_cab: !exterior && !classic_mode && !view.ui.hide_cab,
                cab_sway_x,
                wiper_mask: self.env_state.wiper.pack_u32_words(),
                wiper_mask_active: true,
            });
        self.renderer.set_draw_dissolve(draw_dissolve);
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
            Output::Capture | Output::Composited => Some((self.extent, None, 1.)),
            Output::Readback | Output::Debug => None,
        };
        if let Some((extent, fps, dpi)) = composite {
            anyhow::ensure!(
                extent.iter().all(|x| (1..=16384).contains(x)),
                "invalid window extent"
            );
            let ui = self.overlay.draw(crate::overlay::FrameUi {
                animated_cab: resident.assets.has_animated_cab()
                    || view.cab_car != t.specification().cab.car.0,
                capture: matches!(&output, Output::Capture | Output::Composited),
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
        self.renderer.set_compute_upscale(
            temporal
                .compute_upscale()
                .then_some((self.extent, temporal.tuning.sharpness)),
        );
        self.renderer
            .set_vendor_output(temporal.vendor().then_some(self.extent));
        let frame = self
            .renderer
            .render(self.device, camera, &mut resident.page, scene)?;
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Ui);
        if self.inspector.count.replace(frame.lights.len()) != Some(frame.lights.len()) {
            crate::debug::info(
                "light",
                format!(
                    "{} clustered fixtures, mode={}",
                    frame.lights.len(),
                    self.inspector.settings.mode
                ),
            );
        }
        let offscreen = matches!(&output, Output::Capture | Output::Composited);
        let window = matches!(&output, Output::Window { .. } | Output::Debug);
        if let Output::Window { handle, extent, .. } = output {
            if self.presenter.is_none() {
                self.presenter = Some(if temporal.vendor() {
                    self.device
                        .create_temporal_chain(handle, crate::desktop::FRAGMENT, temporal)?
                } else {
                    self.device
                        .create_swapchain(handle, crate::desktop::FRAGMENT)?
                });
            }
            if temporal.vendor() {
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
                    near: self.inspector.near,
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
        }
        if let Some((request, query)) = self.inspector.pending.take() {
            if matches!(query, inspect::Query::Capture(..))
                && std::env::var_os("OPENBVE_PAGE_PROFILE").is_some()
            {
                eprintln!("Capture {:?}", frame.tile_stats(self.device)?);
            }
            let snapshot = inspect::Snapshot {
                device: self.device,
                frame,
                physical: self.extent,
                assets: &resident.assets,
                draws: &draws,
                sources: &self.sources,
                route: r,
                camera,
                settings,
            };
            request.complete(snapshot.run(query));
        }
        if window {
            return Ok(Vec::new());
        }
        if offscreen {
            if std::env::var_os("OPENBVE_PAGE_PROFILE").is_some() {
                eprintln!("Capture {:?}", frame.tile_stats(self.device)?);
            }
            return Ok(
                crate::ui::capture(self.device, &frame.buffer, self.extent, frame.output)?
                    .into_iter()
                    .map(|p| {
                        let [r, g, b, _] = p.to_le_bytes();
                        u32::from_be_bytes([0, r, g, b])
                    })
                    .collect(),
            );
        }
        if temporal.compute_upscale() {
            return Ok(frame
                .capture_color(self.device, Some(self.extent))?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]]))
                .collect());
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
    fn car_body_follows_axle_chord_on_curve_with_asymmetric_overhang() -> Result<()> {
        let route = crate::demo_route()?;
        let axles = [-8.415, 7.185];
        let z = 400.;
        let state = RenderState {
            position: TrackDistance(z),
            ..Default::default()
        };
        let car = car_pose(&World::new(&route), state, axles, false, true)?;
        let rear = route.track.follow(TrackDistance(z + axles[0]), true)?;
        let front = route.track.follow(TrackDistance(z + axles[1]), true)?;
        let middle = offset(car, DVec3::Z * ((axles[0] + axles[1]) * 0.5));
        let cant = ((0.5 * (front.cant.atan() + rear.cant.atan())).tan() / front.gauge.0).atan();
        let pivot = middle.position.0 - (rear.position.0 + front.position.0) * 0.5;
        assert!((pivot.length() - front.gauge.0 * (0.5 * cant).sin().abs()).abs() < 1e-8);
        assert!(
            car.orientation
                .direction
                .dot((front.position.0 - rear.position.0).normalize())
                > 0.999999
        );
        assert!((car.position.0 - pose(&route, z)?.position.0).length() > 0.01);
        Ok(())
    }

    #[test]
    fn camera_follows_resident_section_during_budget_fallback() {
        for mode in [Camera::Cab, Camera::Track, Camera::Exterior] {
            assert_eq!(resident_camera(mode, None), mode);
            assert_eq!(resident_camera(mode, Some(false)), Camera::Cab);
            assert_ne!(resident_camera(mode, Some(true)), Camera::Cab);
        }
        assert_eq!(resident_camera(Camera::Track, Some(true)), Camera::Track);
    }

    #[test]
    fn cab_follows_driver_and_track_camera_stays_put() -> Result<()> {
        let r = test_track(0)?;
        let dat = crate::demo_train()?;
        let a = Train::new(dat.clone(), 10., 0.)?;
        let b = Train::new(dat, 80., 0.)?;
        let world = World::new(&r);
        let at = |t: &Train, c| eye(&world, t, c, 0, 50., 1.);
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

    fn test_track(accuracy: u8) -> Result<Route> {
        Ok(openbve_formats::route::parse_route(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/route.csv"),
            &format!("With Track\n0,.Accuracy {accuracy}\n500,.Limit 80"),
            1,
        )?)
    }

    #[test]
    fn cab_uses_independent_spatial_axle_motion_and_cant_without_stationary_drift() -> Result<()> {
        let rough = test_track(4)?;
        let smooth = test_track(0)?;
        let train = Train::new(crate::demo_train()?, 100., 0.)?;
        let cab = |route: &Route, alpha| eye(&World::new(route), &train, Camera::Cab, 0, 0., alpha);
        let a = cab(&rough, 0.)?;
        let b = cab(&smooth, 0.)?;
        assert_eq!(a.position, cab(&rough, 1.)?.position);
        assert_eq!(b.orientation, Orientation64::IDENTITY);
        assert!((a.position.0.y - b.position.0.y).abs() > 1e-5);
        assert!(a.orientation.direction.x.abs() > 1e-6);
        assert!(a.orientation.direction.y.abs() > 1e-6);
        assert!(a.orientation.side.y.abs() > 1e-6);
        Ok(())
    }

    #[test]
    fn custom_route_loading_screen_resolves_relative_and_parent_paths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let route_dir = dir.path().join("Railway/Route");
        let sibling_dir = dir.path().join("Railway/Object");
        std::fs::create_dir_all(&route_dir)?;
        std::fs::create_dir_all(&sibling_dir)?;
        let route_file = route_dir.join("test.csv");
        let local = route_dir.join("TML2025L1.png");
        let sibling = sibling_dir.join("custom_bg.png");
        std::fs::write(&route_file, "")?;
        std::fs::write(&local, b"png")?;
        std::fs::write(&sibling, b"png")?;
        assert_eq!(resolve_loading_screen(Some(&route_file), ""), None);
        assert_eq!(
            resolve_loading_screen(Some(&route_file), "missing.png"),
            None
        );
        assert_eq!(
            resolve_loading_screen(Some(&route_file), "tml2025l1.png"),
            Some(local)
        );
        assert_eq!(
            resolve_loading_screen(Some(&route_file), r"..\Object\custom_bg.png"),
            Some(sibling)
        );
        Ok(())
    }
}
