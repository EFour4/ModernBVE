//! Astronomical solar ephemeris and track-bearing sun direction solver.
//!
//! Computes physically grounded solar elevation and azimuth from calendar date,
//! local simulation clock time, latitude, and longitude (NOAA solar equations),
//! and maps the celestial sun into ModernBVE's left-handed world frame (`+X` right,
//! `+Y` up, `+Z` forward at route departure heading) and live curved track frames.

use glam::{DVec3, Vec3};
use std::f64::consts::{PI, TAU};

/// Calendar date used for solar declination and equation of time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolarDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl SolarDate {
    pub const fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if month < 1 || month > 12 || day < 1 || day > 31 {
            return None;
        }
        let max_day = days_in_month(year, month);
        if day > max_day {
            return None;
        }
        Some(Self { year, month, day })
    }

    pub const fn is_leap_year(year: i32) -> bool {
        (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
    }

    /// 1-based ordinal day of year (`1..=366`).
    pub const fn day_of_year(self) -> u16 {
        let mut total = 0u16;
        let mut m = 1u8;
        while m < self.month {
            total += days_in_month(self.year, m) as u16;
            m += 1;
        }
        total + self.day as u16
    }

    pub const fn days_in_year(self) -> u16 {
        if Self::is_leap_year(self.year) {
            366
        } else {
            365
        }
    }

    /// Parse `YYYY-MM-DD` (or `MM-DD`, defaulting to 2026).
    pub fn parse_ymd(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let parts: Vec<&str> = trimmed.split('-').collect();
        match parts.as_slice() {
            [y, m, d] => Self::new(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?),
            [m, d] => Self::new(2026, m.parse().ok()?, d.parse().ok()?),
            _ => None,
        }
    }

    pub fn format_ymd(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if SolarDate::is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Quick season / date selector for solar ephemeris.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeasonPreset {
    /// Use the route/current date (defaults to summer-midday June 21 when unspecified).
    #[default]
    RouteOrCurrent,
    /// Vernal equinox (March 20).
    SpringEquinox,
    /// Summer solstice (June 21).
    SummerSolstice,
    /// Autumnal equinox (September 23).
    AutumnEquinox,
    /// Winter solstice (December 21).
    WinterSolstice,
    /// Explicit user date (`YYYY-MM-DD`).
    Custom(SolarDate),
}

impl SeasonPreset {
    pub fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        match lower.as_str() {
            "" | "route" | "current" | "default" | "auto" => Some(Self::RouteOrCurrent),
            "spring" | "spring_equinox" | "equinox_spring" | "mar20" => Some(Self::SpringEquinox),
            "summer" | "summer_solstice" | "solstice_summer" | "jun21" => {
                Some(Self::SummerSolstice)
            }
            "autumn" | "fall" | "autumn_equinox" | "equinox_autumn" | "sep23" => {
                Some(Self::AutumnEquinox)
            }
            "winter" | "winter_solstice" | "solstice_winter" | "dec21" => {
                Some(Self::WinterSolstice)
            }
            _ => SolarDate::parse_ymd(value).map(Self::Custom),
        }
    }

    pub fn resolve(self, current_or_route_date: SolarDate) -> SolarDate {
        match self {
            Self::RouteOrCurrent => current_or_route_date,
            Self::SpringEquinox => SolarDate {
                year: current_or_route_date.year,
                month: 3,
                day: 20,
            },
            Self::SummerSolstice => SolarDate {
                year: current_or_route_date.year,
                month: 6,
                day: 21,
            },
            Self::AutumnEquinox => SolarDate {
                year: current_or_route_date.year,
                month: 9,
                day: 23,
            },
            Self::WinterSolstice => SolarDate {
                year: current_or_route_date.year,
                month: 12,
                day: 21,
            },
            Self::Custom(date) => date,
        }
    }

    pub fn token(self) -> String {
        match self {
            Self::RouteOrCurrent => "current".into(),
            Self::SpringEquinox => "spring".into(),
            Self::SummerSolstice => "summer".into(),
            Self::AutumnEquinox => "autumn".into(),
            Self::WinterSolstice => "winter".into(),
            Self::Custom(d) => d.format_ymd(),
        }
    }
}

/// Built-in geographical presets for quick route setup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RegionPreset {
    HongKong,
    Tokyo,
    Taipei,
    London,
    Custom {
        latitude_deg: f64,
        longitude_deg: f64,
    },
}

impl RegionPreset {
    pub const fn coords(self) -> (f64, f64, f64) {
        match self {
            Self::HongKong => (22.3, 114.2, 8.0),
            Self::Tokyo => (35.7, 139.7, 9.0),
            Self::Taipei => (25.0, 121.6, 8.0),
            Self::London => (51.5, -0.1, 0.0),
            Self::Custom {
                latitude_deg,
                longitude_deg,
            } => (latitude_deg, longitude_deg, (longitude_deg / 15.0).round()),
        }
    }

    pub fn from_coords(latitude_deg: f64, longitude_deg: f64) -> Self {
        for preset in [Self::HongKong, Self::Tokyo, Self::Taipei, Self::London] {
            let (lat, lon, _) = preset.coords();
            if (lat - latitude_deg).abs() < 0.25 && (lon - longitude_deg).abs() < 0.25 {
                return preset;
            }
        }
        Self::Custom {
            latitude_deg,
            longitude_deg,
        }
    }
}

/// Computed celestial sun position in standard astronomical horizon coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolarAngles {
    /// Elevation angle above the horizon in radians (`-π/2..=π/2`).
    pub elevation_rad: f64,
    /// Clockwise compass azimuth from true North in radians (`0 = N, π/2 = E, π = S, 3π/2 = W`).
    pub azimuth_rad: f64,
    /// Solar declination in radians.
    pub declination_rad: f64,
    /// Solar hour angle in radians (negative in morning, positive in afternoon).
    pub hour_angle_rad: f64,
}

impl SolarAngles {
    pub fn elevation_deg(self) -> f64 {
        self.elevation_rad.to_degrees()
    }

    pub fn azimuth_deg(self) -> f64 {
        self.azimuth_rad.to_degrees()
    }
}

/// Solve astronomical sun elevation and clockwise-from-North azimuth using the
/// NOAA fractional-year solar equations.
///
/// If `tz_offset_hours` is `None`, the local civil standard meridian is approximated
/// cleanly as `(longitude_deg / 15.0).round()` (with exact `+8h` for Hong Kong / Taiwan
/// and `+9h` for Japan).
pub fn solar_position(
    date: SolarDate,
    local_seconds_since_midnight: f64,
    latitude_deg: f64,
    longitude_deg: f64,
    tz_offset_hours: Option<f64>,
) -> SolarAngles {
    let lat_deg = latitude_deg.clamp(-89.9, 89.9);
    let lon_deg = longitude_deg.clamp(-180.0, 180.0);
    let tz = tz_offset_hours.unwrap_or_else(|| (lon_deg / 15.0).round());

    let sec = local_seconds_since_midnight.rem_euclid(86_400.0);
    let hours = sec / 3600.0;
    let minutes = sec / 60.0;

    // Fractional year gamma in radians (NOAA Global Monitoring Division formulation).
    let days_year = f64::from(date.days_in_year());
    let gamma = (TAU / days_year) * (f64::from(date.day_of_year() - 1) + (hours - 12.0) / 24.0);

    let eq_time_min = 229.18
        * (0.000075 + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());

    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();

    let time_offset_min = eq_time_min + 4.0 * lon_deg - 60.0 * tz;
    let true_solar_time_min = (minutes + time_offset_min).rem_euclid(1440.0);
    let ha_deg = true_solar_time_min / 4.0 - 180.0;
    let ha = ha_deg.to_radians();

    let lat = lat_deg.to_radians();
    let sin_elev = (lat.sin() * decl.sin() + lat.cos() * decl.cos() * ha.cos()).clamp(-1.0, 1.0);
    let elev = sin_elev.asin();
    let cos_elev = elev.cos().max(1e-8);

    // Clockwise from North:
    // East component = -cos(decl) * sin(ha)
    // North component = (sin(decl) - sin(lat) * sin(elev)) / cos(lat)
    let east = -decl.cos() * ha.sin();
    let north = (decl.sin() - lat.sin() * sin_elev) / lat.cos().max(1e-8);
    let az = east.atan2(north).rem_euclid(TAU);
    let _ = cos_elev;

    SolarAngles {
        elevation_rad: elev,
        azimuth_rad: az,
        declination_rad: decl,
        hour_angle_rad: ha,
    }
}

/// Convert celestial `(elevation_rad, azimuth_rad)` into ModernBVE's world frame
/// where world `+Z` corresponds to `initial_departure_heading_deg` (`0 = N, 90 = E, 180 = S, 270 = W`),
/// `+X` is right of departure (`heading + 90°`), and `+Y` is Up.
///
/// Because track curves already rotate scenery and train poses in world XZ, this world-space
/// vector naturally sweeps sunlight and shadows across curved exterior track and the 3D cab.
pub fn world_sun_direction(angles: SolarAngles, initial_departure_heading_deg: f64) -> Vec3 {
    let rel_az = angles.azimuth_rad - initial_departure_heading_deg.to_radians();
    let cos_el = angles.elevation_rad.cos();
    let v = Vec3::new(
        (cos_el * rel_az.sin()) as f32,
        angles.elevation_rad.sin() as f32,
        (cos_el * rel_az.cos()) as f32,
    );
    v.normalize_or_zero()
}

/// Extract the live horizontal track tangent yaw in radians (clockwise from world `+Z`).
pub fn track_tangent_yaw(forward: DVec3) -> f64 {
    if forward.x * forward.x + forward.z * forward.z < 1e-12 {
        0.0
    } else {
        forward.x.atan2(forward.z)
    }
}

/// Sun direction expressed in the train/cab's live local frame (`+Z` train forward,
/// `+X` train right, `+Y` up) coupled to `(initial_departure_heading_deg + live_track_tangent_yaw)`.
pub fn solar_direction_in_track_frame(
    angles: SolarAngles,
    initial_departure_heading_deg: f64,
    track_tangent_yaw_rad: f64,
) -> Vec3 {
    let live_heading_deg = initial_departure_heading_deg + track_tangent_yaw_rad.to_degrees();
    world_sun_direction(angles, live_heading_deg)
}

/// Normalize a compass heading in degrees to `[0, 360)`.
pub fn normalize_heading_deg(deg: f64) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    deg.rem_euclid(360.0)
}

/// Compute approximate solar elevation color tint (linear-friendly RGB) and relative direct intensity.
pub fn solar_tint_and_intensity(elevation_rad: f64) -> (Vec3, f32) {
    let el_deg = elevation_rad.to_degrees() as f32;
    if el_deg <= -6.0 {
        // Astronomical night / subtle moonlight tint.
        return (Vec3::new(0.28, 0.36, 0.56), 0.04);
    }
    if el_deg < 0.0 {
        let t = ((el_deg + 6.0) / 6.0).clamp(0.0, 1.0);
        let color = Vec3::new(0.28, 0.36, 0.56).lerp(Vec3::new(1.0, 0.42, 0.18), t);
        return (color, 0.04 + 0.18 * t * t);
    }
    let warm_t = (el_deg / 18.0).clamp(0.0, 1.0);
    let smooth = warm_t * warm_t * (3.0 - 2.0 * warm_t);
    let horizon_color = Vec3::new(1.0, 0.50, 0.22);
    let midday_color = Vec3::new(1.0, 0.97, 0.92);
    let color = horizon_color.lerp(midday_color, smooth);
    let intensity = 0.22 + 0.78 * (elevation_rad.sin() as f32).clamp(0.0, 1.0).powf(0.45);
    (color, intensity)
}

/// Helper constant re-exported for callers needing radians/degrees checks.
pub const FULL_TURN_RAD: f64 = 2.0 * PI;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokyo_summer_vs_winter_solstice_1500_and_1630() {
        let (lat, lon, tz) = RegionPreset::Tokyo.coords();
        let summer = SolarDate {
            year: 2026,
            month: 6,
            day: 21,
        };
        let winter = SolarDate {
            year: 2026,
            month: 12,
            day: 21,
        };

        let s15 = solar_position(summer, 15.0 * 3600.0, lat, lon, Some(tz));
        let s1630 = solar_position(summer, 16.5 * 3600.0, lat, lon, Some(tz));
        let w15 = solar_position(winter, 15.0 * 3600.0, lat, lon, Some(tz));
        let w1630 = solar_position(winter, 16.5 * 3600.0, lat, lon, Some(tz));

        // Summer afternoon in Tokyo (solar noon ~11:41 JST at 139.7E): ~45.8 deg at 15:00, ~28 deg at 16:30.
        assert!(
            (44.0..=48.0).contains(&s15.elevation_deg()),
            "summer 15:00 elev={}",
            s15.elevation_deg()
        );
        assert!(
            (25.0..=32.0).contains(&s1630.elevation_deg()),
            "summer 16:30 elev={}",
            s1630.elevation_deg()
        );
        // Winter afternoon in Tokyo: low southwestern sun (~13-18 deg at 15:00, near sunset at 16:30).
        assert!(
            (11.0..=20.0).contains(&w15.elevation_deg()),
            "winter 15:00 elev={}",
            w15.elevation_deg()
        );
        assert!(
            (-3.0..=4.0).contains(&w1630.elevation_deg()),
            "winter 16:30 elev={}",
            w1630.elevation_deg()
        );
        // Summer sun is much higher and further north-of-west than winter sun at identical clock time.
        assert!(s15.elevation_deg() > w15.elevation_deg() + 25.0);
        assert!(s15.azimuth_deg() > w15.azimuth_deg() + 25.0);
        // Sun descends between 15:00 and 16:30 in both seasons.
        assert!(s1630.elevation_deg() < s15.elevation_deg() - 15.0);
        assert!(w1630.elevation_deg() < w15.elevation_deg() - 10.0);
    }

    #[test]
    fn hong_kong_summer_noon_nearly_overhead_winter_south() {
        let (lat, lon, tz) = RegionPreset::HongKong.coords();
        let summer = SolarDate {
            year: 2026,
            month: 6,
            day: 21,
        };
        let winter = SolarDate {
            year: 2026,
            month: 12,
            day: 21,
        };
        // Hong Kong solar noon is ~12:24 HKT (longitude 114.2E vs 120E meridian).
        let s_noon = solar_position(summer, 12.4 * 3600.0, lat, lon, Some(tz));
        let w_noon = solar_position(winter, 12.4 * 3600.0, lat, lon, Some(tz));
        assert!(
            s_noon.elevation_deg() > 86.0,
            "HK summer noon elev={}",
            s_noon.elevation_deg()
        );
        assert!(
            (42.0..=47.0).contains(&w_noon.elevation_deg()),
            "HK winter noon elev={}",
            w_noon.elevation_deg()
        );
        assert!(
            (170.0..=190.0).contains(&w_noon.azimuth_deg()),
            "HK winter noon az={}",
            w_noon.azimuth_deg()
        );
    }

    #[test]
    fn track_curve_yaw_rotates_sun_consistently_in_world_and_cab_frames() {
        // Sun directly in the East (azimuth = 90 deg, elevation = 30 deg).
        let east_sun = SolarAngles {
            elevation_rad: 30f64.to_radians(),
            azimuth_rad: 90f64.to_radians(),
            declination_rad: 0.0,
            hour_angle_rad: 0.0,
        };
        // Departing North (0 deg): East sun shines from train's right (+X).
        let straight = solar_direction_in_track_frame(east_sun, 0.0, 0.0);
        assert!((straight.x - 30f32.to_radians().cos()).abs() < 1e-5);
        assert!(straight.z.abs() < 1e-5);

        // After curving 90 degrees right (now heading East, track_dir = +X):
        // East sun now shines straight ahead (+Z in train/cab frame).
        let curved_yaw = track_tangent_yaw(DVec3::X);
        let after_right_curve = solar_direction_in_track_frame(east_sun, 0.0, curved_yaw);
        assert!(after_right_curve.x.abs() < 1e-5);
        assert!((after_right_curve.z - 30f32.to_radians().cos()).abs() < 1e-5);

        // Verify world-frame direction rotated by train inverse yaw matches track-frame formula!
        let world = world_sun_direction(east_sun, 0.0);
        let train_right = DVec3::new(curved_yaw.cos(), 0.0, -curved_yaw.sin());
        let train_fwd = DVec3::new(curved_yaw.sin(), 0.0, curved_yaw.cos());
        let proj = Vec3::new(
            world.as_dvec3().dot(train_right) as f32,
            world.y,
            world.as_dvec3().dot(train_fwd) as f32,
        );
        assert!((proj - after_right_curve).length() < 1e-5);
    }
}
