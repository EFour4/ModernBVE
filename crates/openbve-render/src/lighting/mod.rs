//! Hybrid lighting between the coverage resolve and TAA. Both paths
//! consume the same camera-relative surface, motion and material buffers.
mod atmosphere;
mod environment;
mod fallback;
pub use atmosphere::{Atmosphere, LookStyle, SkyMode, WeatherParams, WeatherStage};
pub use environment::Environment;
mod scene;
pub use scene::{BlasKey, PageUpload, RayVolume, RoutePage};

use crate::{
    Camera, Draw, Frame, RenderError, Renderer,
    frame::{FrameScene, Result, allocate},
    geometry::SplineRun,
};
use RenderError::Invalid;
use glam::Vec3;
use openbve_math::{FloatingOrigin, WorldPos64};
use openbve_rhi::{
    AccelerationDevice, Buffer, CommandEncoder, Device, Queue, RayTracingTier, Shader,
};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtMode {
    #[default]
    Auto,
    On,
    Off,
    Path,
}
impl std::str::FromStr for RtMode {
    type Err = RenderError;
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            "path" => Ok(Self::Path),
            _ => Err(Invalid("--rt requires auto, on, path or off")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingPath {
    Inline,
    Raster,
}

impl RtMode {
    /// Even an explicit request must remain usable on FL11 and non-RT GPUs.
    pub fn select(self, tier: RayTracingTier) -> LightingPath {
        match (self, tier) {
            (Self::Off, _) | (_, RayTracingTier::Unsupported) => LightingPath::Raster,
            _ => LightingPath::Inline,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IrradianceProbe {
    pub center: WorldPos64,
    pub radius: f32,
    pub irradiance: Vec3,
}

pub struct Scene<'a, D: Device> {
    pub draws: &'a [Draw<'a>],
    pub runs: &'a [SplineRun],
    pub mips: &'a [&'a D::Buffer],
    /// Per draw from polished (0) to diffuse (1). Empty selects diffuse.
    pub roughness: &'a [f32],
    /// World direction from the surface towards the sun (+Z forward).
    pub sun: Vec3,
    pub probes: &'a [IrradianceProbe],
}

enum Passes<P> {
    Raster {
        clear: P,
        shadows: P,
        wide: P,
        light: P,
    },
    Inline {
        temporal: P,
        first: P,
        second: P,
        noisy: P,
    },
}

pub struct LitRenderer<D: AccelerationDevice> {
    path_tracing: bool,
    classic: bool,
    environment: Option<Environment>,
    atmosphere: Atmosphere,
    draw_dissolve: Vec<u8>,
    exposure: f32,
    light_distance: f32,
    fog: Option<openbve_formats::route::Fog>,
    rr: bool,
    base: Renderer<D>,
    passes: Passes<D::Pipeline>,
    composite: D::Pipeline,
    exposure_hist: D::Pipeline,
    exposure_adapt: D::Pipeline,
    pool: scene::Pool<D::Blas>,
    resolution: u32,
    route_light: Option<[u32; 2]>,
}

pub use environment::LocalLight;
const COMMON: &str = include_str!("common.wgsl");
const EXPOSURE: &str = include_str!("exposure.wgsl");

impl<D: AccelerationDevice> LitRenderer<D> {
    pub fn new(device: &D, mode: RtMode) -> Result<Self> {
        let compile =
            |source: &str, entry: &str| device.create_compute_pipeline(Shader::new(source, entry));
        let passes = match mode.select(device.capabilities().ray_tracing) {
            LightingPath::Inline => {
                device.prepare_rays()?;
                let shader = [COMMON, include_str!("inline.wgsl")].join("\n");
                Passes::Inline {
                    temporal: compile(&shader, "temporal")?,
                    first: compile(&shader, "wavelet_one")?,
                    second: compile(&shader, "wavelet_two")?,
                    noisy: compile(&shader, "noisy")?,
                }
            }
            LightingPath::Raster if mode == RtMode::Path => {
                return Err(Invalid(
                    "path tracing requires DXR 1.1 or Vulkan ray queries",
                ));
            }
            LightingPath::Raster => Passes::Raster {
                clear: compile(fallback::SHADOWS, "clear_shadows")?,
                shadows: compile(fallback::SHADOWS, "shadows")?,
                wide: compile(fallback::SHADOWS, "shadow_strips")?,
                light: compile(&[COMMON, fallback::WGSL].join("\n"), "fallback")?,
            },
        };
        Ok(Self {
            path_tracing: mode == RtMode::Path,
            rr: false,
            classic: false,
            environment: None,
            atmosphere: Atmosphere::default(),
            draw_dissolve: Vec::new(),
            exposure: 1.,
            light_distance: 400.,
            fog: None,
            passes,
            base: Renderer::new(device)?,
            composite: compile(COMMON, "composite")?,
            exposure_hist: compile(EXPOSURE, "exposure_hist")?,
            exposure_adapt: compile(EXPOSURE, "exposure_adapt")?,
            pool: scene::Pool::new(),
            resolution: 512,
            route_light: None,
        })
    }
    /// Material arrays are device resources independent of the lighting pipeline.
    pub fn take_materials(&mut self, old: &mut Self) {
        std::mem::swap(&mut self.base.materials, &mut old.base.materials);
    }
    pub fn release_page(&mut self) {
        self.base.release_storage();
        self.environment = None;
        self.pool = scene::Pool::new();
        self.base.materials = crate::material::Materials::empty();
    }
    /// Park the active page's texture arrays and pipeline off-screen without
    /// releasing ping-pong storage so a return jump can restore it immediately.
    pub fn park_page_materials(&mut self) -> crate::ParkedMaterials<D> {
        self.reset();
        self.pool = scene::Pool::new();
        crate::ParkedMaterials(std::mem::replace(
            &mut self.base.materials,
            crate::material::Materials::empty(),
        ))
    }
    /// Swap active and parked page materials on an instant camera/station switch.
    pub fn swap_parked_materials(&mut self, parked: &mut crate::ParkedMaterials<D>) {
        std::mem::swap(&mut self.base.materials, &mut parked.0);
        self.reset();
    }
    /// Restore parked materials directly when no resident page is currently active.
    pub fn install_parked_materials(&mut self, parked: crate::ParkedMaterials<D>) {
        self.base.materials = parked.0;
        self.reset();
    }
    pub fn set_diagnostics(&mut self, settings: crate::Diagnostics) {
        let mut previous = self.base.diagnostics;
        previous.pick = settings.pick;
        previous.capture = settings.capture;
        previous.motion_blur = settings.motion_blur;
        if previous != settings {
            self.base.invalidate_history();
        }
        self.base.diagnostics = settings;
    }
    pub fn set_classic(&mut self, classic: bool) -> Result<()> {
        if classic && self.path() != LightingPath::Raster {
            return Err(Invalid("Classic requires raster lighting"));
        }
        if self.classic != classic {
            self.reset();
        }
        self.classic = classic;
        Ok(())
    }
    pub fn set_route_fog(&mut self, fog: Option<openbve_formats::route::Fog>) {
        self.fog = fog;
    }
    pub fn set_light_distance(&mut self, metres: f32) {
        self.light_distance = metres.max(400.);
    }
    pub fn set_environment(&mut self, next: Environment) {
        self.exposure = next.adapt(self.environment.as_ref(), self.exposure);
        self.environment = Some(next);
    }
    pub fn set_atmosphere(&mut self, atmosphere: Atmosphere) {
        self.atmosphere = atmosphere;
    }
    pub fn set_draw_dissolve(&mut self, dissolve: Vec<u8>) {
        self.draw_dissolve = dissolve;
    }
    pub fn set_ray_reconstruction(&mut self, enabled: bool) -> Result<()> {
        if enabled && self.path() != LightingPath::Inline {
            return Err(Invalid("Ray Reconstruction requires hardware ray tracing"));
        }
        if enabled != self.rr {
            self.base.invalidate_history();
            self.rr = enabled;
        }
        Ok(())
    }
    pub fn ray_volume(&self, camera: Camera, sun: Vec3) -> Option<RayVolume> {
        (self.path() == LightingPath::Inline)
            .then(|| RayVolume::with_distance(camera, sun, self.path_tracing, self.light_distance))
    }
    pub fn path(&self) -> LightingPath {
        match self.passes {
            Passes::Inline { .. } => LightingPath::Inline,
            Passes::Raster { .. } => LightingPath::Raster,
        }
    }
    pub fn set_coverage_samples(&mut self, count: u32) -> Result<()> {
        self.base.set_coverage_samples(count)
    }
    pub fn set_shadow_resolution(&mut self, resolution: u32) -> Result<()> {
        if !(16..=4096).contains(&resolution) {
            return Err(Invalid("cascade resolution"));
        }
        self.resolution = resolution;
        self.reset();
        Ok(())
    }
    pub fn reset(&mut self) {
        self.base.reset();
        self.environment = None;
    }
    /// RouteManager2/Climate/Atmosphere.cs defaults both colors to
    /// Color24.LightGrey. Preserve the standalone renderer's neutral
    /// 25% fill / 75% direct setup when no route is active.
    pub fn set_route_lighting(&mut self, lighting: openbve_formats::route::Lighting) {
        let colors = [lighting.ambient, lighting.directional].map(|color| {
            let [r, g, b] = color.unwrap_or([178; 3]);
            u32::from_le_bytes([r, g, b, 255])
        });
        if self.route_light != Some(colors) {
            self.route_light = Some(colors);
            self.reset();
        }
    }
    pub fn set_ui_atlas(&mut self, device: &D, pixels: &[u32]) -> Result<()> {
        self.base.atlas.update(device, pixels)
    }
    /// Append these words and the resolved RGBA8 offset to the very end
    /// of the next frame buffer, ready for the swapchain fragment shader.
    pub fn set_presentation_metadata(&mut self, words: Vec<u32>) {
        self.base.presentation = words;
    }
    pub fn set_compute_upscale(&mut self, target: Option<([u32; 2], u8)>) {
        self.base.upscale_target = target;
    }
    /// The train draw suffix uses per-pixel sorted glass instead of weighted blending.
    pub fn set_vehicle_start(&mut self, start: usize) {
        self.base.vehicle_start = u32::try_from(start).unwrap_or(u32::MAX);
    }
    pub fn set_vendor_output(&mut self, extent: Option<[u32; 2]>) {
        self.base.set_vendor_output(extent);
    }

    /// Images are decoded and color-keyed by openbve-formats.
    pub fn set_textures(
        &mut self,
        device: &D,
        images: Vec<openbve_formats::RawImageRgba8>,
    ) -> Result<()> {
        self.base.set_textures(device, images)
    }
    pub fn set_prepared_textures(
        &mut self,
        device: &D,
        prepared: crate::PreparedTextures,
    ) -> Result<()> {
        let mut upload = prepared.begin_upload();
        upload.advance(device, u64::MAX)?;
        self.install_textures(upload)
    }
    pub fn install_textures(&mut self, upload: crate::TextureUpload<D>) -> Result<()> {
        self.base.materials = upload.finish()?;
        self.reset();
        Ok(())
    }
    /// Return the previous set for retirement outside the page swap.
    pub fn swap_textures(
        &mut self,
        mut upload: crate::TextureUpload<D>,
    ) -> Result<crate::TextureUpload<D>> {
        let active = upload
            .ready
            .as_mut()
            .ok_or(Invalid("unfinished texture transfer"))?;
        std::mem::swap(&mut self.base.materials, active);
        // A streamed page still depicts the same world. History contains
        // depth, color, normals and moments, never page-local resource IDs.
        // Route changes, jumps and camera cuts explicitly reset the renderer.
        self.base.invalidate_residency();
        Ok(upload)
    }
    pub fn render(
        &mut self,
        device: &D,
        camera: Camera,
        page: &mut RoutePage<'_, D>,
        scene: Scene<'_, D>,
    ) -> Result<&Frame<D>> {
        let sun = scene.sun.try_normalize().ok_or(Invalid("sun direction"))?;
        if scene.draws.len() > 65535 * 64
            || (!scene.roughness.is_empty() && scene.roughness.len() != scene.draws.len())
            || scene.roughness.iter().any(|r| !(0.0..=1.0).contains(r))
        {
            return Err(Invalid("draw material table"));
        }
        let inline = self.path() == LightingPath::Inline;
        openbve_rhi::profile::switch(openbve_rhi::profile::Pass::Tlas);
        let (tlas, prepared) = if inline && scene.runs.is_empty() && scene.draws.len() >= 8192 {
            // Large corridor pages have tens of thousands of bounds. Only
            // send immutable draw data and reusable CPU scratch to the worker.
            let job = self
                .base
                .visibility_job(camera, page.gpu.indices.size_bytes() / 4)?;
            let draws = scene.draws;
            std::thread::scope(|scope| -> Result<_> {
                let worker = std::thread::Builder::new()
                    .name("visibility".into())
                    .spawn_scoped(scope, move || job.run(draws, 0));
                let tlas = self.tlas(device, page, camera, &scene);
                let prepared = match worker {
                    Ok(handle) => Some(
                        handle
                            .join()
                            .map_err(|_| Invalid("visibility worker interrupted"))??,
                    ),
                    Err(_) => None,
                };
                Ok((tlas?, prepared))
            })?
        } else if inline {
            (self.tlas(device, page, camera, &scene)?, None)
        } else {
            (None, None)
        };
        let trace = |buffer: &D::Buffer, groups| {
            if let Some(tlas) = &tlas {
                device.trace_rays(tlas, buffer, groups)?;
            }
            Ok(())
        };
        let plan = LightingPlan {
            classic: self.classic,
            environment: self.environment.as_ref(),
            atmosphere: self.atmosphere,
            draw_dissolve: &self.draw_dissolve,
            exposure: self.exposure,
            light_distance: self.light_distance,
            fog: self.fog,
            draws: scene.draws,
            rr: self.rr,
            shadows: self.base.diagnostics.shadows.unwrap_or_default(),
            raw: self.base.diagnostics.rays.is_some_and(|v| v.raw) && !self.rr,
            path_tracing: self.path_tracing,
            passes: &self.passes,
            composite: &self.composite,
            exposure_hist: &self.exposure_hist,
            exposure_adapt: &self.exposure_adapt,
            trace: &trace,
            resolution: self.resolution,
            sun,
            roughness: scene.roughness,
            probes: scene.probes,
            empty: tlas.is_none(),
            route_light: self.route_light,
        };
        self.base.render_frame(
            device,
            camera,
            FrameScene {
                prepared,
                atlas: &page.gpu,
                identity: Some(page.identity.clone()),
                draws: scene.draws,
                runs: scene.runs,
                mips: scene.mips,
            },
            Some(plan),
        )
    }
}

type Trace<'a, B> = dyn Fn(&B, [u32; 3]) -> Result<()> + 'a;

pub(crate) struct LightingPlan<'a, D: Device> {
    pub(crate) rr: bool,
    shadows: crate::Shadows,
    raw: bool,
    classic: bool,
    pub(crate) environment: Option<&'a Environment>,
    atmosphere: Atmosphere,
    draw_dissolve: &'a [u8],
    exposure: f32,
    light_distance: f32,
    fog: Option<openbve_formats::route::Fog>,
    draws: &'a [Draw<'a>],
    path_tracing: bool,
    passes: &'a Passes<D::Pipeline>,
    composite: &'a D::Pipeline,
    exposure_hist: &'a D::Pipeline,
    exposure_adapt: &'a D::Pipeline,
    trace: &'a Trace<'a, D::Buffer>,
    resolution: u32,
    sun: Vec3,
    roughness: &'a [f32],
    probes: &'a [IrradianceProbe],
    empty: bool,
    route_light: Option<[u32; 2]>,
}

#[derive(Clone, Copy)]
pub(crate) struct LightingHistory {
    pub(crate) svgf: Option<u32>,
    pub(crate) exposure_state: Option<u32>,
}

pub(crate) struct Packed {
    pub lights: Vec<LocalLight>,
    pub input: usize,
    pub history: Option<LightingHistory>,
    pub copy: Option<(u32, u32, u32)>,
    pub exposure_copy: Option<(u32, u32, u32)>,
    pub exposure_state: Option<u32>,
}

impl<D: Device> LightingPlan<'_, D> {
    pub fn pack(
        &self,
        words: &mut u32,
        data: &mut Vec<u32>,
        base: usize,
        camera: Camera,
        phase: u32,
        last: Option<LightingHistory>,
    ) -> Result<Packed> {
        let n = data[1] * data[2];
        let input = data.len();
        let mut header = [0u32; 72];
        if let Some(fog) = self.fog
            && let Some((start, end)) = fog.range
            && (end as f32) > start as f32
        {
            let [r, g, b] = fog.color;
            header[40] = (start as f32).to_bits();
            header[41] = (end as f32).to_bits();
            header[42] = u32::from_le_bytes([r, g, b, 255]);
        }
        header[11] = phase;
        header[39] = self.light_distance.to_bits();
        // NewRenderer.cs:327-336 uses camera-locked light for the 3D cab in legacy mode.
        // When astronomical solar ephemeris is active, keep world-space sun so curved track
        // sweeps sunlight smoothly across the 3D cab interior too.
        let cab_light = if !self.classic && self.atmosphere.solar_ephemeris {
            self.sun.as_dvec3()
        } else {
            camera.eye.orientation.transform_vector(self.sun.as_dvec3())
        };
        header[36..39].copy_from_slice(&cab_light.as_vec3().to_array().map(f32::to_bits));
        if let Some(colors) = self.route_light {
            header[20..22].copy_from_slice(&colors);
        }
        if !self.classic {
            self.atmosphere.pack_header(&mut header, camera);
        }
        data[base + 16] = allocate(words, header.len() as u32)?;
        data.resize(input + header.len(), 0);
        header[2..5].copy_from_slice(&self.sun.to_array().map(f32::to_bits));
        let count = data[3].max(1);
        header[5] = allocate(words, count)?;
        if self.roughness.is_empty() {
            data.resize(data.len() + count as usize, 1f32.to_bits());
        } else {
            data.extend(self.roughness.iter().map(|r| r.to_bits()));
        }
        let mut lights = Vec::new();
        if self.classic {
            header[23] = 1;
        } else if let Some(env) = self.environment {
            lights = env.pack(
                &mut header,
                words,
                data,
                environment::PackDraws {
                    draws: self.draws,
                    dissolve: self.draw_dissolve,
                },
                camera,
                self.exposure,
            )?;
        }
        let mut packed = Packed {
            lights,
            input,
            history: None,
            copy: None,
            exposure_copy: None,
            exposure_state: None,
        };
        let mut svgf_history = None;
        match self.passes {
            Passes::Raster { .. } => {
                let cascades = fallback::prepare(camera, self.sun, self.resolution, self.shadows)?;
                header[6] = allocate(words, cascades.len() as u32)?;
                data.extend(cascades);
                header[8] = self.resolution;
                header[10] = u32::try_from(self.probes.len())
                    .ok()
                    .filter(|n| *n <= u32::MAX / 8)
                    .ok_or(Invalid("probe count"))?;
                header[9] = allocate(words, header[10] * 8)?;
                let origin = FloatingOrigin::new(camera.eye.position);
                for p in self.probes {
                    let pos = origin.relative(p.center).0;
                    if !pos.is_finite()
                        || !p.radius.is_finite()
                        || p.radius <= 0.
                        || !p.irradiance.is_finite()
                        || p.irradiance.min_element() < 0.
                    {
                        return Err(Invalid("irradiance probe"));
                    }
                    data.extend(pos.extend(p.radius).to_array().map(f32::to_bits));
                    data.extend(p.irradiance.extend(0.).to_array().map(f32::to_bits));
                }
                // Keep all CPU lighting input (header through probes) contiguous.
                if (*words - data[base + 16]) as usize != data.len() - input {
                    return Err(Invalid("non-contiguous lighting upload"));
                }
                // Even a 512 map can leave one lane painting 262144 texels
                // for a roof. Word 79 advertises the queue. CPU clears 80.
                if self.resolution >= 512 && self.shadows.strength > 0. {
                    data[base + 79] = allocate(words, 4 * 262144)?;
                }
                header[7] = allocate(
                    words,
                    u32::from(self.shadows.count.clamp(1, 4)) * self.resolution * self.resolution,
                )?;
                header[0] = allocate(words, n)?;
            }
            Passes::Inline { .. } => {
                // Private inline-lighting dispatch in trace.{wgsl,hlsl}. Trace
                // the sun, diffuse path, bounce shadow and glossy path in one
                // invocation. Keep only the six hit words used by SVGF.
                data[14] = 0x8000_0004;
                data[15] = allocate(words, n * 6)?;
                header[17] = data[15];
                header[22] = u32::from(match data[base + 61] {
                    2 => true,
                    3 => self.path_tracing,
                    1 => data[base + 63] > 1,
                    _ => false,
                });
                data[base + 66] = allocate(words, n)?;
                data[base + 67] = u32::from(self.raw);
                if data[base + 61] == 1 {
                    data[base + 62] = 1;
                }
                if self.rr || self.raw {
                    // Linear RGB and world-space glossy hit distance, four f32s.
                    // The native denoiser's two histories are unnecessary for RR.
                    header[18] = allocate(words, 4 * n)?;
                } else {
                    let history_words = n * 8;
                    header[12] = allocate(words, history_words)?;
                    if let Some(prev_svgf) = last.and_then(|h| h.svgf) {
                        packed.copy = Some((prev_svgf, header[12], history_words));
                        header[16] = 1;
                    }
                    header[13] = allocate(words, history_words)?;
                    svgf_history = Some(header[13]);
                    // The temporal pass consumes previous history before the
                    // wavelet passes need their intermediate RGB storage.
                    header[14] = header[12];
                }
                header[15] = u32::from(self.empty);
            }
        }
        let mut exposure_state = None;
        if !self.classic && self.environment.is_some() && self.atmosphere.auto_exposure {
            let state = allocate(words, 4)?;
            let hist = allocate(words, 256 * 16)?;
            header[52] = state;
            header[53] = hist;
            if let Some(prev_exp) = last.and_then(|h| h.exposure_state) {
                packed.exposure_copy = Some((prev_exp, state, 4));
            }
            exposure_state = Some(state);
            packed.exposure_state = Some(state);
        }
        if svgf_history.is_some() || exposure_state.is_some() {
            packed.history = Some(LightingHistory {
                svgf: svgf_history,
                exposure_state,
            });
        }
        header[1] = allocate(words, n * 8)?;
        header[19] = allocate(words, n)?; // emission bypasses diffuse lighting and SVGF
        data[input..input + header.len()].copy_from_slice(&header);
        Ok(packed)
    }

    pub fn execute(
        &self,
        device: &D,
        mut encoder: D::Encoder,
        buffer: &D::Buffer,
        groups: [u32; 3],
        draws: u32,
    ) -> Result<D::Encoder> {
        match self.passes {
            Passes::Raster {
                clear,
                shadows,
                wide,
                light,
            } => {
                let size = self.resolution.div_ceil(8);
                let count = u32::from(self.shadows.count.clamp(1, 4));
                if self.shadows.strength > 0. {
                    encoder.dispatch(clear, buffer, [size, size, count])?;
                }
                if draws > 0 && self.shadows.strength > 0. {
                    encoder.dispatch(
                        shadows,
                        buffer,
                        [draws.min(65535), count, draws.div_ceil(65535)],
                    )?;
                    if self.resolution >= 512 {
                        encoder.dispatch(wide, buffer, [4096, 1, 1])?;
                    }
                }
                encoder.dispatch(light, buffer, groups)?;
                encoder.dispatch(self.composite, buffer, groups)?;
            }
            Passes::Inline {
                temporal,
                first,
                second,
                noisy,
            } => {
                if !self.empty {
                    device.queue().submit(encoder)?;
                    (self.trace)(buffer, groups)?;
                    encoder = device.create_encoder();
                }
                encoder.mark(openbve_rhi::profile::Pass::Resolve);
                if self.rr || self.raw {
                    encoder.dispatch(noisy, buffer, groups)?;
                } else {
                    for pass in [temporal, first, second] {
                        encoder.dispatch(pass, buffer, groups)?;
                    }
                }
            }
        }
        if !self.classic && self.environment.is_some() && self.atmosphere.auto_exposure {
            encoder.dispatch(self.exposure_hist, buffer, [16, 16, 1])?;
            encoder.dispatch(self.exposure_adapt, buffer, [1, 1, 1])?;
        }
        Ok(encoder)
    }
}
