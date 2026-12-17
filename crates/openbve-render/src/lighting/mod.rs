//! Hybrid lighting between the four-sample resolve and TAA. Both paths
//! consume the same camera-relative surface, motion and material buffers.
mod fallback;
mod scene;
pub use scene::{BlasKey, PageUpload, RoutePage};

use crate::{
    Camera, Draw, Frame, RenderError, Renderer,
    frame::{FrameScene, Result, allocate},
    geometry::SplineRun,
};
use RenderError::Invalid;
use glam::Vec3;
use openbve_math::{FloatingOrigin, WorldPos64};
use openbve_rhi::{AccelerationDevice, CommandEncoder, Device, Queue, RayTracingTier, Shader};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtMode {
    #[default]
    Auto,
    On,
    Off,
}
impl std::str::FromStr for RtMode {
    type Err = RenderError;
    fn from_str(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            _ => Err(Invalid("--rt requires auto, on or off")),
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
        light: P,
    },
    Inline {
        generate: P,
        bounce: P,
        temporal: P,
        first: P,
        second: P,
    },
}

pub struct LitRenderer<D: AccelerationDevice> {
    base: Renderer<D>,
    passes: Passes<D::Pipeline>,
    composite: D::Pipeline,
    pool: scene::Pool<D::Blas>,
    resolution: u32,
    route_light: Option<[u32; 2]>,
}

const COMMON: &str = include_str!("common.wgsl");

impl<D: AccelerationDevice> LitRenderer<D> {
    pub fn new(device: &D, mode: RtMode) -> Result<Self> {
        let compile =
            |source: &str, entry: &str| device.create_compute_pipeline(Shader::new(source, entry));
        let passes = match mode.select(device.capabilities().ray_tracing) {
            LightingPath::Inline => {
                let shader = [COMMON, include_str!("inline.wgsl")].join("\n");
                Passes::Inline {
                    generate: compile(&shader, "generate_rays")?,
                    bounce: compile(&shader, "bounce_rays")?,
                    temporal: compile(&shader, "temporal")?,
                    first: compile(&shader, "wavelet_one")?,
                    second: compile(&shader, "wavelet_two")?,
                }
            }
            LightingPath::Raster => Passes::Raster {
                clear: compile(fallback::SHADOWS, "clear_shadows")?,
                shadows: compile(fallback::SHADOWS, "shadows")?,
                light: compile(&[COMMON, fallback::WGSL].join("\n"), "fallback")?,
            },
        };
        Ok(Self {
            passes,
            base: Renderer::new(device)?,
            composite: compile(COMMON, "composite")?,
            pool: scene::Pool::new(),
            resolution: 512,
            route_light: None,
        })
    }
    pub fn path(&self) -> LightingPath {
        match self.passes {
            Passes::Inline { .. } => LightingPath::Inline,
            Passes::Raster { .. } => LightingPath::Raster,
        }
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
        self.reset();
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
        let tlas = if self.path() == LightingPath::Inline {
            self.tlas(device, page, camera, &scene)?
        } else {
            None
        };
        let trace = |buffer: &D::Buffer, groups| {
            if let Some(tlas) = &tlas {
                device.trace_rays(tlas, buffer, groups)?;
            }
            Ok(())
        };
        let plan = LightingPlan {
            passes: &self.passes,
            composite: &self.composite,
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
                atlas: &page.gpu,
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
    passes: &'a Passes<D::Pipeline>,
    composite: &'a D::Pipeline,
    trace: &'a Trace<'a, D::Buffer>,
    resolution: u32,
    sun: Vec3,
    roughness: &'a [f32],
    probes: &'a [IrradianceProbe],
    empty: bool,
    route_light: Option<[u32; 2]>,
}

#[derive(Clone, Copy)]
pub(crate) struct LightingHistory(u32);

pub(crate) struct Packed {
    pub input: usize,
    pub history: Option<LightingHistory>,
    pub copy: Option<(u32, u32, u32)>,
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
        let mut header = [0u32; 22];
        if let Some(colors) = self.route_light {
            header[20..22].copy_from_slice(&colors);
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
        let mut packed = Packed {
            input,
            history: None,
            copy: None,
        };
        match self.passes {
            Passes::Raster { .. } => {
                let cascades = fallback::prepare(camera, self.sun, self.resolution)?;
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
                header[7] = allocate(words, 4 * self.resolution * self.resolution)?;
            }
            Passes::Inline { .. } => {
                data[14] = 4; // central and disk sun samples, cosine hemisphere, glossy
                data[15] = allocate(words, n * 32)?;
                header[17] = data[15];
                header[18] = allocate(words, n * 8)?;
                header[11] = phase;
                let history_words = n * 8;
                header[12] = allocate(words, history_words)?;
                if let Some(last) = last {
                    packed.copy = Some((last.0, header[12], history_words));
                    header[16] = 1;
                }
                header[13] = allocate(words, history_words)?;
                packed.history = Some(LightingHistory(header[13]));
                header[14] = allocate(words, n * 4)?;
                header[15] = u32::from(self.empty);
            }
        }
        header[0] = allocate(words, n)?;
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
        bins: u32,
    ) -> Result<D::Encoder> {
        match self.passes {
            Passes::Raster {
                clear,
                shadows,
                light,
            } => {
                let size = self.resolution.div_ceil(8);
                encoder.dispatch(clear, buffer, [size, size, 4])?;
                encoder.dispatch(shadows, buffer, [bins, 4, 16])?;
                encoder.dispatch(light, buffer, groups)?;
            }
            Passes::Inline {
                generate,
                bounce,
                temporal,
                first,
                second,
            } => {
                for pass in [generate, bounce] {
                    encoder.dispatch(pass, buffer, groups)?;
                    device.queue().submit(encoder)?;
                    (self.trace)(buffer, groups)?;
                    encoder = device.create_encoder();
                }
                for pass in [temporal, first, second] {
                    encoder.dispatch(pass, buffer, groups)?;
                }
            }
        }
        encoder.dispatch(self.composite, buffer, groups)?;
        Ok(encoder)
    }
}
