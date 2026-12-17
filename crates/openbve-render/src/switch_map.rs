//! RouteManager2/Illustrations/RouteMap.cs, restricted World X/Z projection.
//! Cache the local chords while the simulation is paused. A resize changes
//! only the projection, keeping hit testing and the rendered nodes aligned.
use glam::{DVec2, DVec3};
use openbve_formats::route::{RailId, Route};
use openbve_math::{Track, TrackDistance};

pub struct SwitchMap {
    middle: DVec2,
    span: DVec2,
    lines: Vec<(DVec2, DVec2, bool)>,
}

fn point(v: DVec3) -> DVec2 {
    DVec2::new(v.x, -v.z)
}

pub struct Projection {
    offset: DVec2,
    scale: f64,
}

impl Projection {
    fn screen(&self, p: DVec2) -> [i32; 2] {
        (p * self.scale + self.offset).round().as_ivec2().to_array()
    }
    pub fn marker(&self, world: DVec3) -> [i32; 2] {
        self.screen(point(world))
    }
}

impl SwitchMap {
    pub fn new(route: &Route, center: f64, radius: f64, selected: impl Fn(f64) -> RailId) -> Self {
        let lo = (center - radius).max(0.);
        let hi = center + radius;
        let mut lines = Vec::new();
        let mut min = DVec2::splat(f64::INFINITY);
        let mut max = DVec2::splat(f64::NEG_INFINITY);
        let mut draw = |rail: RailId, track: &Track| {
            let elements = track.elements();
            let first = elements
                .partition_point(|e| e.start.0 <= lo)
                .saturating_sub(1);
            for e in elements[first..].iter().take_while(|e| e.start.0 < hi) {
                let start = e.start.0.max(lo);
                let end = (e.start.0 + route.settings.config.interval.0).min(hi);
                if start >= end {
                    continue;
                }
                if let (Ok(a), Ok(b)) = (
                    track.follow(TrackDistance(start), false),
                    track.follow(TrackDistance(end), false),
                ) {
                    let a = point(a.position.0);
                    let b = point(b.position.0);
                    min = min.min(a).min(b);
                    max = max.max(a).max(b);
                    lines.push((a, b, selected((start + end) * 0.5) == rail));
                }
            }
        };
        draw(RailId(0), &route.track);
        for (&rail, spans) in &route.secondary {
            for span in spans {
                draw(rail, span);
            }
        }
        if lines.is_empty() {
            min = DVec2::ZERO;
            max = DVec2::ONE;
        }
        lines.sort_by_key(|line| line.2);
        Self {
            middle: (min + max) * 0.5,
            span: (max - min).max(DVec2::ONE),
            lines,
        }
    }
    pub fn projection(&self, [w, h]: [i32; 2]) -> Projection {
        let room = DVec2::new(f64::from(w - 48), f64::from(h - 112)).max(DVec2::ONE);
        let scale = (room / self.span).min_element();
        Projection {
            offset: DVec2::new(f64::from(w) * 0.5, f64::from(h) * 0.5 - 8.) - self.middle * scale,
            scale,
        }
    }
    pub fn segments(
        &self,
        projection: &Projection,
    ) -> impl Iterator<Item = ([i32; 2], [i32; 2], bool)> {
        self.lines
            .iter()
            .map(|&(a, b, active)| (projection.screen(a), projection.screen(b), active))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projection_shares_endpoints_and_hits_after_resize() -> anyhow::Result<()> {
        let route = openbve_formats::route::parse_route(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/switch.csv"),
            "With Track\n0,.Accuracy 0\n500,.Limit 50",
            1,
        )?;
        let map = SwitchMap::new(&route, 200., 100., |p| RailId(i32::from(p >= 200.)));
        for extent in [[1024, 768], [480, 360]] {
            let proj = map.projection(extent);
            let at = proj.marker(route.track.follow(TrackDistance(200.), false)?.position.0);
            assert!(map.segments(&proj).any(|(_, b, active)| active && b == at));
            assert!(map.segments(&proj).any(|(a, _, active)| !active && a == at));
        }
        Ok(())
    }
}
