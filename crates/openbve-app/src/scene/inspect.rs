//! Keep the originating page, material IDs and pixel readback in one frame.
use super::*;
use crate::debug::{self, Request};
use anyhow::{bail, ensure};
use openbve_render::{Aov, Diagnostics, Frame};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub mode: &'static str,
    pub render: Diagnostics,
    pub bc7: bool,
    pub look: openbve_render::lighting::LookStyle,
    pub sky: openbve_render::lighting::SkyMode,
    pub sun_date: openbve_math::SeasonPreset,
    pub heading: Option<f64>,
    pub tunnel_sky_cut: bool,
    pub auto_exposure: bool,
    pub far_fade: bool,
    pub weather: openbve_render::lighting::WeatherStage,
    pub headlight_on: bool,
    pub headlight_high_beam: bool,
}
pub fn aov(value: &str) -> Result<Aov> {
    Ok(match value {
        "final" => Aov::Final,
        "albedo" => Aov::Albedo,
        "normal" => Aov::Normal,
        "roughness" => Aov::Roughness,
        "mip" => Aov::Mip,
        "clusters" => Aov::Clusters,
        "gi" => Aov::Gi,
        _ => bail!("unknown AOV {value}"),
    })
}
impl Settings {
    pub fn json(self) -> Value {
        let s = self.render;
        json!({"light.mode":self.mode,"light.capsule_fit":s.capsule_fit,"light.legacy_glow_fix":s.legacy_glow_fix,
            "r.anisotropy":if s.anisotropy==0{s.native_anisotropy}else{s.anisotropy},
            "r.mip_bias":s.mip_bias,"r.taa":!s.disable_taa,"r.force_mip0":s.force_mip0,"r.scenery_bc7":self.bc7,
            "debug.aov":format!("{:?}",s.aov).to_ascii_lowercase(),
            "env.look":self.look.as_str(),"env.sky":self.sky.as_str(),"env.sun_date":self.sun_date.token(),
            "env.heading":self.heading,"env.tunnel_sky_cut":self.tunnel_sky_cut,
            "env.auto_exposure":self.auto_exposure,"env.far_fade":self.far_fade,
            "env.weather":self.weather.as_str(),
            "env.headlight":if !self.headlight_on{"off"}else if self.headlight_high_beam{"high"}else{"low"}})
    }
    pub fn change(mut self, name: &str, value: &str) -> Result<Self> {
        let on = || match value {
            "on" => Ok(true),
            "off" => Ok(false),
            _ => bail!("expected on or off"),
        };
        match name {
            "light.mode" => {
                self.mode = match value {
                    "classic" => "classic",
                    "enhanced" => "enhanced",
                    "rt" => "rt",
                    "pt" => "pt",
                    _ => bail!("expected classic, enhanced, rt or pt"),
                };
                if self.mode == "pt"
                    && let Some(rays) = &mut self.render.rays
                {
                    rays.gi = 2;
                }
            }
            "light.capsule_fit" => self.render.capsule_fit = on()?,
            "light.legacy_glow_fix" => self.render.legacy_glow_fix = on()?,
            "r.anisotropy" => {
                let v = value.parse()?;
                ensure!((1..=16).contains(&v), "anisotropy range 1..16");
                self.render.anisotropy = v;
            }
            "r.mip_bias" => {
                let v = value.parse()?;
                ensure!((-2.0..=2.0).contains(&v), "bias range -2..2");
                self.render.mip_bias = v;
            }
            "r.taa" => self.render.disable_taa = !on()?,
            "r.force_mip0" => self.render.force_mip0 = on()?,
            "r.scenery_bc7" => self.bc7 = on()?,
            "debug.aov" => self.render.aov = aov(value)?,
            "env.look" => {
                self.look = openbve_render::lighting::LookStyle::parse(value)
                    .context("expected bve or photorealistic")?;
            }
            "env.sky" => {
                self.sky = openbve_render::lighting::SkyMode::parse(value)
                    .context("expected route or physical")?;
            }
            "env.sun_date" => {
                self.sun_date = openbve_math::SeasonPreset::parse(value)
                    .context("expected current, spring, summer, autumn, winter, or YYYY-MM-DD")?;
            }
            "env.heading" => {
                if value.eq_ignore_ascii_case("route") || value.eq_ignore_ascii_case("auto") {
                    self.heading = None;
                } else {
                    let deg = value
                        .parse::<f64>()
                        .context("expected heading degrees or route")?;
                    ensure!(deg.is_finite(), "heading must be finite");
                    self.heading = Some(openbve_math::normalize_heading_deg(deg));
                }
            }
            "env.tunnel_sky_cut" => self.tunnel_sky_cut = on()?,
            "env.auto_exposure" => self.auto_exposure = on()?,
            "env.far_fade" => self.far_fade = on()?,
            "env.weather" => {
                self.weather = openbve_render::lighting::WeatherStage::parse(value).context(
                    "expected route, clear, sunny, partly_cloudy, cloudy, light_rain, rain, or heavy_rain",
                )?;
            }
            "env.headlight" => match value.trim().to_ascii_lowercase().as_str() {
                "off" => self.headlight_on = false,
                "low" => {
                    self.headlight_on = true;
                    self.headlight_high_beam = false;
                }
                "high" => {
                    self.headlight_on = true;
                    self.headlight_high_beam = true;
                }
                _ => bail!("expected off, low, or high"),
            },
            _ => bail!("unknown command, type help"),
        }
        Ok(self)
    }
}

pub enum Query {
    FirstFrame(PathBuf, bool),
    Capture(Aov, Option<PathBuf>),
    Pixel([u32; 2]),
    Lights(f64, f64),
}
pub struct Inspector {
    pub warning: Option<String>,
    pub settings: Settings,
    pub near: f32,
    pub blur_strength: f64,
    pub pending: Option<(Request, Query)>,
    pub extent: [u32; 2],
    pub dpi: f64,
    pub camera: Option<openbve_render::Camera>,
    pub count: Option<usize>,
    pub samples: u32,
    pub resolution: u32,
}
impl Inspector {
    pub fn new(
        mode: &'static str,
        cfg: &crate::Config,
        aniso: u8,
        samples: u32,
        resolution: u32,
    ) -> Self {
        let get = |k| cfg.get("quality", k).unwrap_or_default();
        let n = |k, default, max| get(k).parse::<u8>().unwrap_or(default).clamp(1, max);
        let f = |k, default: f32| {
            get(k)
                .parse::<f32>()
                .ok()
                .filter(|x| x.is_finite())
                .unwrap_or(default)
        };
        let rays = openbve_render::RaySettings {
            sun: get("rtSun") != "false",
            layers: n("cutoutLayers", 48, 128),
            ao: match get("rtao") {
                "off" => 0,
                "medium" => 2,
                "high" => 4,
                _ => 1,
            },
            gi: match get("rtgi") {
                "off" => 0,
                "multi" => 2,
                "one" => 1,
                _ => {
                    if mode == "pt" {
                        2
                    } else {
                        1
                    }
                }
            },
            bounces: n("giBounces", 3, 4),
            samples: n("spp", 1, 4),
            reach: f("giDistance", 3200.).clamp(1., 10000.),
            reflection: match get("reflections") {
                "off" => 0.,
                "all" => 1.01,
                _ => f("roughness", 0.45).clamp(0., 1.),
            },
            raw: get("denoiser") == "raw",
        };
        Self {
            warning: None,
            near: f("nearclipscenery", f("nearclipbase", 0.15)).clamp(0.01, 5.),
            settings: Settings {
                mode,
                render: Diagnostics {
                    native_anisotropy: aniso,
                    rays: Some(rays),
                    shadows: Some(openbve_render::Shadows {
                        count: n("shadowcascades", 4, 4),
                        reach: match get("shadowdrawdistance") {
                            "Near" => 150.,
                            "Far" => 500.,
                            "VeryFar" => 800.,
                            "ViewingDistance" => f("viewingDistance", 600.).clamp(200., 3200.),
                            _ => 300.,
                        },
                        strength: if get("shadowresolution") == "Off" {
                            0.
                        } else {
                            f("shadowstrength", 0.7).clamp(0., 1.)
                        },
                        bias: f("shadowbias", 0.000005).clamp(0., 0.01),
                        normal: f("shadownormalbias", 0.8).clamp(0., 5.),
                        filter: if get("shadowsmooth") == "false" {
                            0.
                        } else {
                            f("shadowfilterradius", 1.5).clamp(0., 5.)
                        },
                        cull: get("shadowfiltercascades") == "true",
                    }),
                    cab_near: f("nearclipcab", 0.).clamp(0., 1.),
                    disable_taa: get("upscaler") == "off",
                    mip_bias: (f("transparencyMode", 1.).clamp(0., 2.) - 1.) * 0.5,
                    capsule_fit: get("capsuleFit") != "false",
                    legacy_glow_fix: get("legacyGlow") != "preserve",
                    suppress_glow: get("legacyGlow") == "suppress",
                    ..Default::default()
                },
                bc7: false,
                look: cfg
                    .get("environment", "look")
                    .and_then(openbve_render::lighting::LookStyle::parse)
                    .unwrap_or_default(),
                sky: cfg
                    .get("environment", "sky")
                    .and_then(openbve_render::lighting::SkyMode::parse)
                    .unwrap_or_default(),
                sun_date: cfg
                    .get("environment", "sunDate")
                    .and_then(openbve_math::SeasonPreset::parse)
                    .unwrap_or_default(),
                heading: None,
                tunnel_sky_cut: cfg.get("environment", "tunnelSkyCut") != Some("false"),
                auto_exposure: cfg.get("environment", "autoExposure") != Some("false"),
                far_fade: cfg.get("environment", "farFade") != Some("false"),
                weather: cfg
                    .get("environment", "weather")
                    .and_then(openbve_render::lighting::WeatherStage::parse)
                    .unwrap_or_default(),
                headlight_on: !cfg
                    .get("environment", "headlight")
                    .is_some_and(|v| v.eq_ignore_ascii_case("off")),
                headlight_high_beam: cfg
                    .get("environment", "headlight")
                    .is_some_and(|v| v.eq_ignore_ascii_case("high")),
            },
            blur_strength: match get("motionBlur") {
                "Low" => 0.0025,
                "Medium" => 0.0040,
                "High" => 0.0064,
                _ => 0.,
            },
            pending: None,
            extent: [0, 0],
            dpi: 1.,
            camera: None,
            count: None,
            samples,
            resolution,
        }
    }
    pub fn begin(
        &mut self,
        camera: openbve_render::Camera,
        extent: [u32; 2],
        dpi: f64,
        temporal: openbve_rhi::TemporalOptions,
    ) -> Diagnostics {
        if self.extent != extent || self.dpi != dpi || self.camera.is_none() {
            debug::event(
                debug::Level::Info,
                "render",
                format!(
                    "physical={}x{} internal={}x{} dpi={dpi} {temporal:?}",
                    extent[0], extent[1], camera.extent[0], camera.extent[1]
                ),
                json!({"physical":extent,"render":camera.extent,"dpi":dpi,
                    "reconstruction":format!("{:?}",temporal.reconstruction),"generation":format!("{:?}",temporal.generation)}),
            );
        }
        self.camera = Some(camera);
        self.extent = extent;
        self.dpi = dpi;
        let mut d = self.settings.render;
        if let Some((_, query)) = &self.pending {
            match query {
                Query::FirstFrame(..) => {
                    d.capture = Some(Aov::Final);
                    d.pick = Some([camera.extent[0] / 2, camera.extent[1] * 2 / 3]);
                }
                Query::Capture(view, _) => d.capture = Some(*view),
                Query::Pixel([x, y]) if *x < extent[0] && *y < extent[1] => {
                    d.pick = Some([
                        x * camera.extent[0] / extent[0],
                        y * camera.extent[1] / extent[1],
                    ])
                }
                _ => {}
            }
        }
        if !d.disable_taa || temporal.reconstruction != openbve_rhi::Reconstruction::Native {
            d.mip_bias += (camera.extent[0] as f32 / extent[0].max(1) as f32).log2() - 0.5;
        }
        d
    }
}
impl<D: AccelerationDevice + DesktopDevice> Graphics<'_, D> {
    pub(super) fn render_state(&self) -> Value {
        let i = &self.inspector;
        let c = i.camera;
        let temporal = self.sources.temporal;
        let gpu = self.device.adapter_info();
        let pso = self.device.pipeline_cache_stats();
        let rebar = self.device.rebar_stats();
        json!({"physical":i.extent,"render":c.map(|v|v.extent),"dpi":i.dpi,
            "camera":c.map(|v|json!({"world":v.eye.position.0.to_array(),"forward":v.eye.orientation.direction.to_array(),"up":v.eye.orientation.up.to_array(),"vertical_fov_deg":(2.0*(1./v.projection.y_axis.y).atan()).to_degrees()})),
            "traffic":self.resident.as_ref().map(|r|r.assets.traffic_state()),
            "route":self.sources.route,"train":self.sources.train,"cvars":i.settings.json(),
            "adapter":gpu.name,"driver":gpu.driver,"rt":format!("{:?}",self.renderer.path()),
            "upscaler":format!("{:?}",temporal.reconstruction),"frame_generation":format!("{:?}",temporal.generation),
            "multiplier":temporal.tuning.multiplier,"ray_reconstruction":temporal.ray_reconstruction(),"lights":i.count,
            "viewing_distance":self.sources.viewing.metres(),"budget_mib":self.sources.budget>>20,"temporal_profile":temporal.tuning.profile,"shadow_resolution":i.resolution,
            "coverage_samples":i.samples,"native_sampler":i.settings.render.native_anisotropy,"explicit_filter":i.settings.render.anisotropy!=0,
            "rebar_upload_mode":rebar.mode.as_str(),
            "rebar":{"requested":rebar.requested.as_str(),"mode":rebar.mode.as_str(),"ring_bytes":rebar.ring_bytes,"uploaded_bytes":rebar.uploaded_bytes,"uploads":rebar.uploads,"fallbacks":rebar.fallbacks},
            "pipeline_cache":{"pso_hits":pso.pso_hits,"pso_misses":pso.pso_misses,"pso_invalidations":pso.pso_invalidations,"pso_bytes":pso.pso_bytes,"init_ms":pso.init_ms,"precompiled_shaders":pso.precompiled_shader_hits,"disk_shaders":pso.disk_shader_hits,"source_compiles":pso.source_shader_compiles}})
    }
    pub(super) fn apply_options(&mut self, c: &crate::Config) -> Result<String> {
        use openbve_render::lighting::{LightingPath, RtMode};
        let opts = crate::Options::live(c)?;
        let mut temporal = opts.temporal()?;
        let (viewing, samples) = crate::scene_settings(c, temporal.reconstruction);
        let hw = crate::hardware::current();
        let cap = hw
            .texture_budget()
            .min(self.device.adapter_info().hardware.texture_budget());
        let budget = opts
            .budget
            .filter(|&m| m != 0)
            .map_or(cap, |m| cap.min(u64::from(m) << 20));
        let resolution = crate::shadow_resolution(c);
        let classic = opts.graphics == Some(crate::cli::Graphics::Classic);
        let samples = crate::hardware::coverage(hw, samples, classic);
        let trace = hw.hardware_rt && opts.rt != RtMode::Off && !classic;
        let mode = if classic {
            "classic"
        } else if trace && opts.rt == RtMode::Path {
            "pt"
        } else if trace {
            "rt"
        } else {
            "enhanced"
        };
        let native = self.inspector.settings.render.native_anisotropy;
        let mut next = Inspector::new(mode, c, native, samples, resolution);
        let aniso = crate::device_settings(c).anisotropy;
        // The device sampler is immutable. The diagnostic gradient path accepts arbitrary tap counts.
        if aniso != native {
            next.settings.render.anisotropy = aniso;
        }
        next.settings.bc7 = self.sources.bc7;
        next.settings.heading = self.inspector.settings.heading;
        let replacement = if mode != self.inspector.settings.mode {
            let mut new = LitRenderer::new(self.device, if trace { opts.rt } else { RtMode::Off })?;
            ensure!(
                !trace || new.path() == LightingPath::Inline,
                "hardware ray queries unavailable"
            );
            new.set_classic(classic)?;
            Some(new)
        } else {
            None
        };
        if self.sources.temporal != temporal {
            self.presenter = None;
            let bridge = if temporal.vendor() {
                temporal
            } else {
                Default::default()
            };
            if (self.sources.temporal.vendor() || temporal.vendor())
                && let Err(error) = self.device.switch_temporal(bridge)
            {
                next.warning = Some(crate::temporal_warning(&error));
                temporal = Default::default();
                next.settings.render.disable_taa = false;
                self.device.switch_temporal(temporal)?;
            }
            self.sources.temporal = temporal;
        }
        if let Some(mut new) = replacement {
            self.drop_standby("lighting mode changed");
            new.take_materials(&mut self.renderer);
            self.renderer = new;
        }
        self.renderer.set_shadow_resolution(resolution)?;
        self.renderer.set_coverage_samples(samples)?;
        self.renderer
            .set_ray_reconstruction(temporal.ray_reconstruction())?;
        next.pending = self.inspector.pending.take();
        self.inspector = next;
        self.previous.clear();
        self.renderer.reset();
        self.overlay = Default::default();
        if self.sources.viewing.metres() != viewing.metres() || self.sources.budget != budget {
            self.sources.viewing = viewing;
            self.sources.budget = budget;
            self.sources.page_target = budget / 2;
            self.reposition();
        }
        let label = format!(
            "{mode} {:?} FG:{:?}",
            temporal.reconstruction, temporal.generation
        );
        crate::debug::info(
            "render",
            format!(
                "Applied live {label} {temporal:?}, viewing {} m, anisotropy {aniso}, samples {samples}",
                viewing.metres()
            ),
        );
        Ok(label)
    }
    pub(super) fn apply(&mut self, settings: Settings) -> Result<()> {
        use openbve_render::lighting::{LightingPath, RtMode};
        let current = self.inspector.settings;
        if self.sources.temporal.ray_reconstruction() {
            ensure!(
                matches!(settings.mode, "rt" | "pt"),
                "Ray Reconstruction requires inline lighting"
            );
        }
        if settings.mode != current.mode {
            let mode = match settings.mode {
                "rt" => RtMode::On,
                "pt" => RtMode::Path,
                _ => RtMode::Off,
            };
            let mut renderer = LitRenderer::new(self.device, mode)?;
            ensure!(
                mode == RtMode::Off || renderer.path() == LightingPath::Inline,
                "hardware ray queries unavailable"
            );
            renderer.set_classic(settings.mode == "classic")?;
            renderer.set_coverage_samples(if settings.mode == "classic" {
                1
            } else {
                self.inspector.samples
            })?;
            renderer.set_shadow_resolution(self.inspector.resolution)?;
            self.renderer = renderer;
        }
        if settings.bc7 != current.bc7 || settings.mode != current.mode {
            self.sources.bc7 = settings.bc7;
            self.reposition();
        }
        self.inspector.settings = settings;
        Ok(())
    }
}

pub struct Snapshot<'a, D: AccelerationDevice> {
    pub device: &'a D,
    pub frame: &'a Frame<D>,
    pub physical: [u32; 2],
    pub assets: &'a crate::assets::Playback,
    pub draws: &'a [Draw<'a>],
    pub sources: &'a Sources,
    pub route: &'a Route,
    pub camera: openbve_render::Camera,
    pub settings: Diagnostics,
}
impl<D: AccelerationDevice> Snapshot<'_, D> {
    fn material(&self, index: usize) -> Result<Value> {
        let draw = self.draws.get(index).context("stale draw index")?;
        let mesh = self.assets.sources.get(&draw.meshlet.first_index);
        let texture = |id: openbve_render::ImageId| -> Option<Value> {
            let r = self.assets.residency.get(id.0)?;
            let pinned = self.assets.pinned.contains(&id.0);
            Some(
                json!({"path":self.assets.paths.get(&id.0),"native":r.native,"resident":r.extent,"resident_mip":r.first_mip,"levels":r.levels,
                "alpha":format!("{:?}",r.alpha),"pinned":pinned,"format":"RGBA8","bc7_roundtrip":self.assets.bc7_roundtrip.contains(&id.0)}),
            )
        };
        let m=draw.material.map(|m|json!({
            "day":m.texture_override.or(m.day).and_then(texture),"night":m.night.and_then(texture),
            "finish":format!("{:?}",m.finish),"additive":m.additive,"emission":m.emission,"glow":m.glow,
            "two_sided":!m.cull_back_face,"unlit":m.unlit,"night_blend":m.night_blend,
            "no_shadow":m.no_shadow,"wrap":m.wrap,"cross_fade":m.cross_fade
        }));
        Ok(
            json!({"draw":index,"source":mesh.map(|p|p.as_ref()),"color":draw.color,"base_surface":format!("{:?}",draw.surface),"material":m,"streamed_bc_mip":draw.mip}),
        )
    }
    fn lights(&self, center: DVec3, radius: f64, limit: usize) -> Vec<Value> {
        let mut selected = self
            .frame
            .lights
            .iter()
            .map(|l| (l.center.distance(center), l))
            .filter(|(d, _)| *d <= radius)
            .collect::<Vec<_>>();
        selected.sort_by(|a, b| a.0.total_cmp(&b.0));
        selected.into_iter().take(limit).map(|(distance,l)|{
            let source=self.draws.get(l.draw).and_then(|d|self.assets.sources.get(&d.meshlet.first_index));
            json!({"distance":distance,"draw":l.draw,"source":source.map(|s|s.as_ref()),"world":l.center.to_array(),
                "bounds":l.bounds.map(|p|p.to_array()),"type":if self.settings.capsule_fit && l.half_axis.length_squared()>0.{"capsule"}else{"point"},
                "half_axis":l.half_axis.to_array(),"radius":l.radius,"texture":self.draws.get(l.draw).and_then(|d|d.material?.day).and_then(|id|self.assets.paths.get(&id.0)),"intensity_rgb":(l.intensity*7.).to_array()})
        }).collect()
    }
    pub fn run(&self, q: Query) -> Result<Value> {
        match q {
            Query::FirstFrame(path, timetable) => {
                let mut value = self.run(Query::Capture(Aov::Final, Some(path)))?;
                let hit = self
                    .frame
                    .inspect(self.device)?
                    .context("empty first frame depth probe")?;
                let depth = (hit.position - self.camera.eye.position.0)
                    .dot(self.camera.eye.orientation.direction);
                ensure!(depth.is_finite() && depth > 0., "invalid destination depth");
                value["first_frame_depth_m"] = json!(depth);
                value["timetable"] = json!(timetable);
                value["draws"] = json!(self.draws.len());
                Ok(value)
            }
            Query::Pixel(xy) => {
                let pixel = self.settings.pick.context("pixel outside screen")?;
                let Some(hit) = self.frame.inspect(self.device)? else {
                    return Ok(json!({"xy":xy,"hit":null}));
                };
                Ok(
                    json!({"xy":xy,"render_xy":pixel,"surface":format!("{:?}",hit.surface),"gpu_flags":hit.flags,"world":hit.position.to_array(),"hit":self.material(hit.draw)?,
                    "overlay":hit.overlay.map(|id|self.material(id)).transpose()?,"roughness":hit.roughness,
                    "gradient_lod_estimate":hit.lod,"nearest_lights":self.lights(hit.position,f64::INFINITY,6)}),
                )
            }
            Query::Lights(m, radius) => {
                let center = pose(self.route, m)?.position.0;
                Ok(
                    json!({"m":m,"center":center.to_array(),"radius":radius,"lights":self.lights(center,radius,usize::MAX)}),
                )
            }
            Query::Capture(mode, path) => {
                let reconstructed = mode == Aov::Final && self.sources.temporal.enabled();
                let display = reconstructed.then_some(self.physical);
                let [w, h] = display.unwrap_or(self.camera.extent);
                let path = match path {
                    Some(p) => p,
                    None => debug::directory()?.join(format!(
                        "{}-{mode:?}-{}.png",
                        debug::timestamp(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)?
                            .subsec_nanos()
                    )),
                };
                ensure!(
                    path.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("png")),
                    "expected PNG path"
                );
                crate::safety::check_capture(
                    &path,
                    self.sources.train.as_deref(),
                    self.sources.route.as_deref(),
                )?;
                let rgba = self.frame.capture_color(self.device, display)?;
                let file = std::fs::File::create_new(&path)
                    .with_context(|| format!("new PNG {}", path.display()))?;
                use image::ImageEncoder;
                use std::io::Write;
                let mut writer = std::io::BufWriter::new(file);
                image::codecs::png::PngEncoder::new(&mut writer).write_image(
                    &rgba,
                    w,
                    h,
                    image::ExtendedColorType::Rgba8,
                )?;
                writer.flush()?;
                Ok(
                    json!({"path":std::path::absolute(path)?,"width":w,"height":h,"aov":format!("{mode:?}").to_ascii_lowercase(),"stage":"scene before HUD","vendor_reconstructed":reconstructed && !self.sources.temporal.compute_upscale(),"compute_upscaled":reconstructed && self.sources.temporal.compute_upscale()}),
                )
            }
        }
    }
}
#[test]
fn cvars_validate_before_replacing_live_state() {
    let initial = Inspector::new("classic", &crate::Config::default(), 8, 1, 512).settings;
    for (name, value) in [
        ("r.anisotropy", "0"),
        ("r.anisotropy", "17"),
        ("r.mip_bias", "NaN"),
        ("light.mode", "ray"),
        ("r.taa", "yes"),
        ("debug.aov", "shadow"),
    ] {
        assert!(initial.change(name, value).is_err());
    }
    assert!(initial.change("r.mip_bias", "-2").is_ok());
    assert_eq!(initial.json()["r.anisotropy"], 8);
}

#[test]
fn env_cvars_round_trip_and_reject_invalid_values() -> Result<()> {
    let mut s = Inspector::new("enhanced", &crate::Config::default(), 8, 1, 512).settings;
    s = s.change("env.look", "photorealistic")?;
    s = s.change("env.sky", "physical")?;
    s = s.change("env.sun_date", "winter")?;
    s = s.change("env.heading", "135.5")?;
    s = s.change("env.weather", "heavy_rain")?;
    s = s.change("env.auto_exposure", "on")?;
    s = s.change("env.tunnel_sky_cut", "on")?;
    s = s.change("env.far_fade", "off")?;
    s = s.change("env.headlight", "high")?;
    let js = s.json();
    assert_eq!(js["env.look"], "photorealistic");
    assert_eq!(js["env.sky"], "physical");
    assert_eq!(js["env.sun_date"], "winter");
    assert_eq!(js["env.heading"], 135.5);
    assert_eq!(js["env.weather"], "heavy_rain");
    assert_eq!(js["env.auto_exposure"], true);
    assert_eq!(js["env.tunnel_sky_cut"], true);
    assert_eq!(js["env.far_fade"], false);
    assert_eq!(js["env.headlight"], "high");

    s = s.change("env.heading", "route")?;
    assert!(s.heading.is_none());
    s = s.change("env.headlight", "off")?;
    assert_eq!(s.json()["env.headlight"], "off");

    for (name, bad) in [
        ("env.look", "cartoon"),
        ("env.sky", "space"),
        ("env.sun_date", "2026-13-40"),
        ("env.heading", "north"),
        ("env.weather", "typhoon"),
        ("env.headlight", "strobe"),
    ] {
        assert!(s.change(name, bad).is_err(), "{name}={bad} should fail");
    }
    Ok(())
}
