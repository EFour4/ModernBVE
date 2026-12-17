//! Transient appearance data in camera-relative metres. No asset writes.
use super::{Camera, Draw, FloatingOrigin, Result, Vec3, allocate};
use crate::{Placement, Pose, material::Finish};
use std::ops::Range;

pub struct Environment {
    pub background: Range<usize>,
    pub cab_start: usize,
    pub headlamp: Pose,
    pub wetness: f32,
    pub darkness: f32,
    pub seconds: f64,
}

impl Environment {
    pub(super) fn adapt(&self, last: Option<&Self>, exposure: f32) -> f32 {
        // Adapt to authored Track.Brightness transitions in simulation time.
        // Jump and backwards time must not carry the previous tunnel exposure.
        let target = 1. + 1.4 * self.darkness.clamp(0., 1.);
        let Some(delta) = last
            .map(|e| self.seconds - e.seconds)
            .filter(|d| (0.0..=2.).contains(d))
        else {
            return target;
        };
        let rate = if target > exposure { 1.4 } else { 3. };
        target + (exposure - target) * (-rate * delta as f32).exp()
    }
    pub(super) fn pack(
        &self,
        h: &mut [u32],
        words: &mut u32,
        data: &mut Vec<u32>,
        draws: &[Draw<'_>],
        camera: Camera,
        exposure: f32,
    ) -> Result<()> {
        let origin = FloatingOrigin::new(camera.eye.position);
        h[23] = 2;
        h[24] = allocate(words, draws.len().max(1) as u32)?;
        h[25] = self.wetness.clamp(0., 1.).to_bits();
        h[26] = exposure.to_bits();
        h[27..30].copy_from_slice(
            &origin
                .relative(self.headlamp.position)
                .0
                .to_array()
                .map(f32::to_bits),
        );
        h[30..33].copy_from_slice(
            &self
                .headlamp
                .orientation
                .direction
                .as_vec3()
                .to_array()
                .map(f32::to_bits),
        );
        h[33] = self.darkness.clamp(0., 1.).to_bits();
        let mut lamps = Vec::new();
        for (i, d) in draws.iter().enumerate() {
            let mut kind = d.material.map_or(Finish::Matte, |m| m.finish);
            if i >= self.cab_start
                || self.background.contains(&i)
                || d.material.is_some_and(|m| m.texture_override.is_some())
            {
                kind = Finish::Protected;
            }
            data.push(kind as u32);
            if kind != Finish::Fixture {
                continue;
            }
            let pose = match d.placement {
                Placement::Fixed(p) | Placement::Moving { current: p, .. } => p,
                Placement::Spline(_) => continue,
            };
            let mesh = d.meshlet;
            let extent = mesh.max - mesh.min;
            if extent.max_element() > 12. {
                continue;
            }
            let center = (mesh.min + mesh.max) * 0.5;
            let pos = origin.relative(pose.position).0
                + pose
                    .orientation
                    .transform_vector(center.as_dvec3())
                    .as_vec3();
            let dist = pos.length_squared();
            if dist < 45. * 45. && pos.is_finite() {
                let tint =
                    Vec3::new(d.color[0] as f32, d.color[1] as f32, d.color[2] as f32) / 255.;
                lamps.push((dist, pos, tint));
            }
        }
        if draws.is_empty() {
            data.push(0);
        }
        lamps.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut selected: Vec<Vec3> = Vec::new();
        for (_, pos, tint) in lamps {
            if selected.iter().any(|p| p.distance_squared(pos) < 1.) {
                continue;
            }
            selected.push(pos);
            data.extend(pos.extend(1.).to_array().map(f32::to_bits));
            data.extend(tint.extend(1.).to_array().map(f32::to_bits));
            if selected.len() == 8 {
                break;
            }
        }
        h[34] = selected.len() as u32;
        h[35] = allocate(words, 8 * h[34])?;
        Ok(())
    }
}

#[test]
fn adaptation_follows_simulation_and_resets_on_jump() {
    let env = |seconds, darkness| Environment {
        seconds,
        darkness,
        wetness: 0.,
        background: 0..0,
        cab_start: 0,
        headlamp: Pose {
            position: openbve_math::WorldPos64(glam::DVec3::ZERO),
            orientation: openbve_math::Orientation64::IDENTITY,
        },
    };
    let day = env(1., 0.);
    let tunnel = env(1.5, 1.);
    let exposure = tunnel.adapt(Some(&day), 1.);
    assert!((1.01..2.4).contains(&exposure));
    assert_eq!(day.adapt(Some(&tunnel), exposure), 1.);
    assert_eq!(env(20., 1.).adapt(Some(&day), 1.), 2.4);
}
