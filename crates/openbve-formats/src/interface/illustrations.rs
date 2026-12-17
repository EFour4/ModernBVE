//! RouteManager2/Illustrations/RouteMap.cs:112–180, 272–303, 485–575,
//! 1051–1082. Vector geometry in preview pixels, independent of GDI.
use super::*;
use crate::route::{Event, Route, StopMode};
use glam::DVec3;

#[derive(Clone, Debug)]
pub struct StationLabel {
    pub name: String,
    pub map: [f32; 2],
    pub gradient: [f32; 2],
    pub player_stops: bool,
    pub radius: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Illustrations {
    pub map: Vec<[f32; 2]>,
    pub gradient: Vec<[f32; 2]>,
    pub stations: Vec<StationLabel>,
    /// Signed horizontal curve radius in metres, zero for straights.
    pub radii: Vec<f64>,
    pub permille: Vec<f64>,
    pub elevations: Vec<f64>,
    pub distances: Vec<f64>,
}

impl Illustrations {
    pub fn new(route: &Route, width: u32, height: u32) -> Result<Self> {
        let track = route.track.elements();
        if width <= 16 || height <= 32 || track.is_empty() {
            return Err(invalid("invalid preview dimensions or empty track"));
        }
        let events = route
            .events
            .iter()
            .filter_map(|e| match e.kind {
                Event::StationStart(i) if e.element.0 < track.len() => Some((e.element.0, i)),
                _ => None,
            })
            .collect::<Vec<_>>();
        // Keep stationless work-in-progress routes viewable using the full
        // primary track. The reference instead rejects long unstaffed routes.
        let first = events
            .iter()
            .map(|e| e.0)
            .min()
            .unwrap_or_default()
            .saturating_sub(4);
        let last = events
            .iter()
            .map(|e| e.0)
            .max()
            .map_or(track.len() - 1, |i| (i + 8).min(track.len() - 1));
        let elements = &track[first..=last];
        let (mut lo, mut hi) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
        for element in elements {
            lo = lo.min(element.position.0);
            hi = hi.max(element.position.0);
        }
        lo = lo.min(hi - DVec3::ONE);
        let (w, h) = (f64::from(width), f64::from(height));
        let ratio = w / h;
        let mid = (lo + hi) * 0.5;
        let size = hi - lo;
        if size.x / size.z <= ratio {
            let half = 0.5 * size.z * ratio;
            lo.x = mid.x - half;
            hi.x = mid.x + half;
        } else {
            let half = 0.5 * size.x / ratio;
            lo.z = mid.z - half;
            hi.z = mid.z + half;
        }
        let scale_x = (w - 16.) / (hi.x - lo.x);
        let scale_z = (h - 16.) / (hi.z - lo.z);
        let nd = (w - 16.) / (last - first).max(1) as f64;
        let yd = (h - 32.) / size.y;
        let mut data = Self::default();
        for (i, e) in elements.iter().enumerate() {
            let p = e.position.0;
            data.map.push([
                (8. + (p.x - lo.x) * scale_x) as f32,
                (8. + (lo.z - p.z) * scale_z + (h - 16.)) as f32,
            ]);
            // C# uses element ordinal on the x-axis and half-height elevation.
            data.gradient.push([
                (8. + i as f64 * nd) as f32,
                (8. + (h - 32. - 0.5 * (p.y - lo.y) * yd)) as f32,
            ]);
            data.radii.push(e.block.radius);
            data.permille.push(e.block.pitch * 1000.);
            data.elevations.push(p.y);
            data.distances.push(e.start.0);
        }
        for (index, id) in events {
            let station = route
                .stations
                .get(id)
                .ok_or_else(|| invalid("station index"))?;
            if !station.name.is_empty() {
                data.stations.push(StationLabel {
                    name: station.name.clone(),
                    map: data.map[index - first],
                    gradient: data.gradient[index - first],
                    player_stops: matches!(
                        station.stop_mode,
                        StopMode::AllStop | StopMode::PlayerStop | StopMode::PlayerRequest
                    ),
                    radius: 4.,
                });
            }
        }
        Ok(data)
    }
}
