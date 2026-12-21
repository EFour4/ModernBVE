//! Stage E environmental realism settings shared across raster, inline RT, and path tracing.
//!
//! `Atmosphere::default()` preserves exact legacy standalone lighting output so existing
//! golden tests and `Classic` OpenBVE v1.14.1.4 rendering remain untouched.

use crate::Camera;
use glam::Vec3;

/// Visual grading and illuminance balance for modern lighting pipelines
/// (`Enhanced`, `Hybrid RT`, and `Path Tracing`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LookStyle {
    /// Preserve BVE's familiar authored ambient/diffuse brightness while adding dynamic shadows & lights.
    #[default]
    BveBrightnessShadows,
    /// Physical sun & sky illuminance with stronger natural sun-vs-shade contrast and filmic tone rolloff.
    Photorealistic,
}

impl LookStyle {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bve" | "classic_brightness" | "bve_brightness" | "brightness" | "default" => {
                Some(Self::BveBrightnessShadows)
            }
            "photo" | "photorealistic" | "physical" | "realistic" => Some(Self::Photorealistic),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BveBrightnessShadows => "bve",
            Self::Photorealistic => "photorealistic",
        }
    }
}

/// Sky rendering mode for modern lighting pipelines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkyMode {
    /// Render the route's authored `Track.Back` sky cylinder texture.
    #[default]
    RouteSkyTexture,
    /// Physically inspired Rayleigh/Mie atmosphere, animated cloud layer, and horizon-tinted fog.
    PhysicalAtmosphere,
}

impl SkyMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "route" | "texture" | "default" | "legacy" => Some(Self::RouteSkyTexture),
            "physical" | "atmosphere" | "clouds" | "sky" => Some(Self::PhysicalAtmosphere),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RouteSkyTexture => "route",
            Self::PhysicalAtmosphere => "physical",
        }
    }
}

/// 7-stage weather override plus `RouteDefault`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeatherStage {
    #[default]
    RouteDefault,
    Clear,
    Sunny,
    PartlyCloudy,
    Cloudy,
    LightRain,
    Rain,
    HeavyRain,
}

/// Derived atmospheric and precipitation scalars for a weather stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherParams {
    pub cloud_coverage: f32,
    pub haze: f32,
    pub solar_scale: f32,
    pub wetness: f32,
    pub rain_intensity: f32,
}

impl WeatherStage {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "route" | "default" | "route_default" => Some(Self::RouteDefault),
            "clear" | "kaisei" => Some(Self::Clear),
            "sunny" | "fine" | "hare" => Some(Self::Sunny),
            "partly_cloudy" | "partlycloudy" | "partly" | "usugumori" => Some(Self::PartlyCloudy),
            "cloudy" | "overcast" | "kumori" => Some(Self::Cloudy),
            "light_rain" | "lightrain" | "drizzle" | "kosame" => Some(Self::LightRain),
            "rain" | "ame" => Some(Self::Rain),
            "heavy_rain" | "heavyrain" | "storm" | "ooame" => Some(Self::HeavyRain),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RouteDefault => "route",
            Self::Clear => "clear",
            Self::Sunny => "sunny",
            Self::PartlyCloudy => "partly_cloudy",
            Self::Cloudy => "cloudy",
            Self::LightRain => "light_rain",
            Self::Rain => "rain",
            Self::HeavyRain => "heavy_rain",
        }
    }

    /// Map a weather stage into physical sky, sunlight, wet-surface, and precipitation scalars.
    pub fn params(self, route_rain_pct: i32) -> WeatherParams {
        match self {
            Self::RouteDefault => {
                let rain = (route_rain_pct.clamp(0, 100) as f32) / 100.0;
                WeatherParams {
                    cloud_coverage: 0.28 + 0.57 * rain,
                    haze: 0.16 + 0.54 * rain,
                    solar_scale: 1.0 - 0.62 * rain,
                    wetness: rain,
                    rain_intensity: rain,
                }
            }
            Self::Clear => WeatherParams {
                cloud_coverage: 0.06,
                haze: 0.08,
                solar_scale: 1.08,
                wetness: 0.0,
                rain_intensity: 0.0,
            },
            Self::Sunny => WeatherParams {
                cloud_coverage: 0.24,
                haze: 0.15,
                solar_scale: 1.0,
                wetness: 0.0,
                rain_intensity: 0.0,
            },
            Self::PartlyCloudy => WeatherParams {
                cloud_coverage: 0.50,
                haze: 0.26,
                solar_scale: 0.78,
                wetness: 0.0,
                rain_intensity: 0.0,
            },
            Self::Cloudy => WeatherParams {
                cloud_coverage: 0.80,
                haze: 0.44,
                solar_scale: 0.42,
                wetness: 0.08,
                rain_intensity: 0.0,
            },
            Self::LightRain => WeatherParams {
                cloud_coverage: 0.86,
                haze: 0.55,
                solar_scale: 0.34,
                wetness: 0.55,
                rain_intensity: 0.35,
            },
            Self::Rain => WeatherParams {
                cloud_coverage: 0.92,
                haze: 0.68,
                solar_scale: 0.24,
                wetness: 0.85,
                rain_intensity: 0.70,
            },
            Self::HeavyRain => WeatherParams {
                cloud_coverage: 0.98,
                haze: 0.84,
                solar_scale: 0.15,
                wetness: 1.0,
                rain_intensity: 1.0,
            },
        }
    }
}

/// Complete environmental realism parameters packed into lighting header words `44..72`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    pub look: LookStyle,
    pub sky: SkyMode,
    /// Enable tunnel black-background / underground daylight sky-cut (`0..=1` via `sky_cut`).
    pub tunnel_sky_cut: bool,
    /// Smoothed tunnel sky-cut factor (`0.0` = outdoor sky, `1.0` = enclosed underground).
    pub sky_cut: f32,
    /// True when astronomical ephemeris drives sun direction (cab rotates relative to world sun).
    pub solar_ephemeris: bool,
    /// Direct sunlight intensity scale (`0.0..=2.0`), combining elevation and weather transmittance.
    pub solar_intensity: f32,
    /// Direct sunlight RGB color tint (linear-friendly `[0..1]`).
    pub solar_tint: Vec3,
    /// Cloud deck coverage (`0.0..=1.0`).
    pub cloud_coverage: f32,
    /// Atmospheric Mie aerosol haze (`0.0..=1.0`).
    pub atmosphere_haze: f32,
    /// Enable GPU log-luminance histogram temporal auto-exposure.
    pub auto_exposure: bool,
    /// Safe lower EV multiplier clamp.
    pub ev_min: f32,
    /// Safe upper EV multiplier clamp.
    pub ev_max: f32,
    /// Enable smooth ~2s far-distance scenery fade-in and outer-horizon atmospheric blend.
    pub far_fade: bool,
    /// Outer horizon atmospheric blend start distance (metres).
    pub far_fade_start: f32,
    /// Outer horizon atmospheric blend end distance (metres).
    pub far_fade_end: f32,
    /// Simulation time in seconds (drives gentle cloud drift and rain streaks).
    pub sim_time: f32,
    /// Frame/simulation delta time in seconds for GPU temporal auto-exposure (`0` snaps).
    pub dt_seconds: f32,
    /// Precipitation intensity (`0.0..=1.0`).
    pub rain_intensity: f32,
    /// Normalized wiper blade position (`0.0..=1.0`).
    pub wiper_position: f32,
    /// Train forward speed in m/s (airflow coupling for 3D windscreen rain).
    pub train_speed_mps: f32,
    /// Whether the train headlights are illuminated.
    pub headlight_on: bool,
    /// `false` = wide near-track Low Beam, `true` = long narrow High Beam.
    pub headlight_high_beam: bool,
    /// Wiper clear arc freshness (`0.0..=1.0`, updated as wiper sweeps the windscreen).
    pub wiper_freshness: f32,
    /// True when the camera is inside the player train's 3D cab view (enables windscreen raindrops).
    pub in_3d_cab: bool,
    /// Lateral cab sway acceleration/tilt in `-1.0..=1.0` for raindrop streak inertia.
    pub cab_sway_x: f32,
    /// Packed 32-sector (4 bits/sector) dynamic wiper clear mask (`0` = wiped clean, `15` = wet).
    pub wiper_mask: [u32; 4],
    /// True when `wiper_mask` carries live wiper-blade sweep state.
    pub wiper_mask_active: bool,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Self {
            look: LookStyle::BveBrightnessShadows,
            sky: SkyMode::RouteSkyTexture,
            tunnel_sky_cut: false,
            sky_cut: 0.0,
            solar_ephemeris: false,
            solar_intensity: 1.0,
            solar_tint: Vec3::ONE,
            cloud_coverage: 0.28,
            atmosphere_haze: 0.18,
            auto_exposure: false,
            ev_min: 0.45,
            ev_max: 2.65,
            far_fade: false,
            far_fade_start: 500.0,
            far_fade_end: 600.0,
            sim_time: 0.0,
            dt_seconds: 0.0,
            rain_intensity: 0.0,
            wiper_position: 0.0,
            train_speed_mps: 0.0,
            headlight_on: true,
            headlight_high_beam: false,
            wiper_freshness: 0.0,
            in_3d_cab: false,
            cab_sway_x: 0.0,
            wiper_mask: [0u32; 4],
            wiper_mask_active: false,
        }
    }
}

impl Atmosphere {
    /// Pack Stage E parameters into lighting header words `44..76`.
    pub(super) fn pack_header(&self, h: &mut [u32], camera: Camera) {
        let mut flags = 0u32;
        if self.look == LookStyle::Photorealistic {
            flags |= 1 << 0;
        }
        if self.sky == SkyMode::PhysicalAtmosphere {
            flags |= 1 << 1;
        }
        if self.auto_exposure {
            flags |= 1 << 2;
        }
        if self.far_fade {
            flags |= 1 << 3;
        }
        if self.tunnel_sky_cut {
            flags |= 1 << 4;
        }
        if self.solar_ephemeris {
            flags |= 1 << 5;
        }
        if self.headlight_high_beam {
            flags |= 1 << 6;
        }
        if self.headlight_on {
            flags |= 1 << 7;
        }
        if self.in_3d_cab {
            flags |= 1 << 8;
        }
        if self.wiper_mask_active {
            flags |= 1 << 9;
        }
        h[44] = flags;
        h[45] = self.sky_cut.clamp(0.0, 1.0).to_bits();
        h[46] = self.cloud_coverage.clamp(0.0, 1.0).to_bits();
        h[47] = self.atmosphere_haze.clamp(0.0, 1.0).to_bits();
        h[48] = self.sim_time.to_bits();
        h[49] = self.far_fade_start.max(1.0).to_bits();
        h[50] = self.far_fade_end.max(self.far_fade_start + 1.0).to_bits();
        let tint = self.solar_tint.clamp(Vec3::ZERO, Vec3::ONE);
        h[51] = u32::from_le_bytes([
            (tint.x * 255.0).round() as u8,
            (tint.y * 255.0).round() as u8,
            (tint.z * 255.0).round() as u8,
            255,
        ]);
        // Words 52 & 53 are filled with exposure_state & exposure_hist buffer offsets by LightingPlan::pack.
        h[54] = self.dt_seconds.max(0.0).to_bits();
        h[55] = self.ev_min.clamp(0.1, 1.5).to_bits();
        h[56] = self.ev_max.clamp(self.ev_min.max(0.2), 6.0).to_bits();
        h[57] = self.solar_intensity.clamp(0.0, 2.5).to_bits();

        // World-space camera frustum basis for exact per-pixel view rays in sky/fog/rain shaders.
        // Projection m00 = 1 / (aspect * tan(fov_y/2)), m11 = 1 / tan(fov_y/2).
        let proj = camera.projection;
        let inv_tan_x = proj.x_axis.x.abs().max(1e-4);
        let inv_tan_y = proj.y_axis.y.abs().max(1e-4);
        let fwd = camera
            .eye
            .orientation
            .direction
            .as_vec3()
            .normalize_or_zero();
        let right = camera.eye.orientation.side.as_vec3().normalize_or_zero() / inv_tan_x;
        let up = camera.eye.orientation.up.as_vec3().normalize_or_zero() / inv_tan_y;
        h[58..61].copy_from_slice(&fwd.to_array().map(f32::to_bits));
        h[61..64].copy_from_slice(&right.to_array().map(f32::to_bits));
        h[64..67].copy_from_slice(&up.to_array().map(f32::to_bits));

        h[67] = self.rain_intensity.clamp(0.0, 1.0).to_bits();
        h[68] = self.wiper_position.clamp(0.0, 1.0).to_bits();
        h[69] = self.train_speed_mps.abs().to_bits();
        h[70] = self.wiper_freshness.clamp(0.0, 1.0).to_bits();
        h[71] = self.cab_sway_x.clamp(-1.0, 1.0).to_bits();
        h[72..76].copy_from_slice(&self.wiper_mask);
    }
}
