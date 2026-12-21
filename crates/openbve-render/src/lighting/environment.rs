//! Transient appearance data in camera-relative metres. No asset writes.
use super::{Camera, Draw, FloatingOrigin, Result, Vec3, allocate};
use crate::{Placement, Pose, material::Finish};
use std::ops::Range;

/// Exactly the de-duplicated fixtures submitted to the grid this frame.
pub struct LocalLight {
    pub draw: usize,
    pub center: glam::DVec3,
    pub half_axis: Vec3,
    pub bounds: [glam::DVec3; 2],
    pub intensity: Vec3,
    pub radius: f32,
    pub housing_cutoff: f32,
}
pub struct Environment {
    pub background: Range<usize>,
    pub cab_start: usize,
    pub headlamp: Pose,
    pub wetness: f32,
    pub darkness: f32,
    pub seconds: f64,
}

pub(super) struct PackDraws<'a> {
    pub(super) draws: &'a [Draw<'a>],
    pub(super) dissolve: &'a [u8],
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
        scene: PackDraws<'_>,
        camera: Camera,
        exposure: f32,
    ) -> Result<Vec<LocalLight>> {
        let draws = scene.draws;
        let draw_dissolve = scene.dissolve;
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
        h[76..79].copy_from_slice(
            &self
                .headlamp
                .orientation
                .side
                .as_vec3()
                .to_array()
                .map(f32::to_bits),
        );
        h[79..82].copy_from_slice(
            &self
                .headlamp
                .orientation
                .up
                .as_vec3()
                .to_array()
                .map(f32::to_bits),
        );
        let projection =
            camera.projection * origin.view_matrix(camera.eye.position, camera.eye.orientation);
        let frustum = openbve_math::Frustum::from_view_projection(projection)
            .map_err(|_| crate::RenderError::Invalid("light frustum"))?;
        let reach = f32::from_bits(h[39]);
        let mut lamps = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (i, d) in draws.iter().enumerate() {
            let mut kind = d.material.map_or(Finish::Matte, |m| m.finish);
            let is_sky = self.background.contains(&i);
            if i >= self.cab_start
                || is_sky
                || d.material.is_some_and(|m| m.texture_override.is_some())
            {
                kind = Finish::Protected;
            }
            let code = if is_sky { 8u32 } else { kind as u32 };
            let dissolve = if i < self.cab_start && !is_sky {
                u32::from(draw_dissolve.get(i).copied().unwrap_or(0))
            } else {
                0
            };
            data.push(code | (dissolve << 8));
            if kind != Finish::Fixture {
                continue;
            }
            let pose = match d.placement {
                Placement::Fixed(p) | Placement::Moving { current: p, .. } => p,
                Placement::Caster(_) | Placement::Spline(_) => continue,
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
            let emitter_rule = d.material.and_then(|m| m.emitter);
            let light_radius = emitter_rule
                .filter(|r| r.radius.is_finite() && r.radius > 0.0)
                .map_or(RADIUS, |r| r.radius.clamp(2.0, 64.0));
            let sphere = openbve_math::BoundingSphere {
                center: pos.into(),
                radius: light_radius + extent.max_element() * 0.5,
            };
            if frustum.classify_sphere(sphere) == openbve_math::Classification::Outside {
                continue;
            }
            let relative = pos.length() / reach;
            if relative >= 1. {
                continue;
            }
            // Coalesce coincident faces, including reversed Face2 triangles.
            if !seen.insert((pos * 2.).round().as_ivec3()) {
                continue;
            }
            let color = d
                .material
                .map(|m| m.emission)
                .filter(|c| *c != [0; 3])
                .unwrap_or([d.color[0], d.color[1], d.color[2]]);
            let mut tint = Vec3::from_array(color.map(f32::from)) / 255.;
            if let Some(rule) = emitter_rule {
                let rule_rgb = Vec3::from_array(rule.color);
                if rule_rgb.max_element() > 0.001 {
                    tint = rule_rgb;
                }
                if rule.intensity.is_finite() && rule.intensity > 0.0 {
                    tint *= rule.intensity.clamp(0.05, 16.0);
                }
            }
            let t = ((relative - 0.8) * 5.).clamp(0., 1.);
            let fade = (1. - 0.35 * relative) * (1. - t * t * (3. - 2. * t));
            let half = extent * 0.5;
            let o = pose.orientation;
            let rot = glam::DMat3::from_cols(o.side, o.up, o.direction).as_mat3();
            let world = pose.position.0 + pose.orientation.transform_vector(center.as_dvec3());
            let size =
                (rot.x_axis.abs() * half.x + rot.y_axis.abs() * half.y + rot.z_axis.abs() * half.z)
                    .as_dvec3();
            let dominant = if half.x >= half.y.max(half.z) {
                rot.x_axis * half.x
            } else if half.y >= half.z {
                rot.y_axis * half.y
            } else {
                rot.z_axis * half.z
            };
            // A billboard, square light box or point lamp has no strip axis.
            let mut dimensions = extent.to_array();
            dimensions.sort_by(f32::total_cmp);
            let axis = if let Some(rule) = emitter_rule {
                if rule.capsule_length < 0.0 {
                    Vec3::ZERO
                } else if rule.capsule_length > 0.0 {
                    let dir = dominant.try_normalize().unwrap_or(rot.z_axis);
                    dir * (rule.capsule_length * 0.5).clamp(0.1, 6.0)
                } else if dimensions[2] >= 0.4 && dimensions[2] >= 2. * dimensions[1] {
                    dominant
                } else {
                    Vec3::ZERO
                }
            } else if dimensions[2] >= 0.4 && dimensions[2] >= 2. * dimensions[1] {
                dominant
            } else {
                Vec3::ZERO
            };
            let housing_cutoff = emitter_rule
                .filter(|r| r.housing_cutoff.is_finite() && r.housing_cutoff > 0.0)
                .map_or(0.0, |r| r.housing_cutoff.clamp(0.01, 0.95));
            lamps.push(LocalLight {
                draw: i,
                center: world,
                half_axis: axis,
                bounds: [world - size, world + size],
                intensity: tint * fade,
                radius: light_radius,
                housing_cutoff,
            });
        }
        if draws.is_empty() {
            data.push(0);
        }
        if !lamps.is_empty() {
            pack_grid(&lamps, origin, h, words, data)?;
        }
        Ok(lamps)
    }
}

// Camera-relative 16 m cells. The GPU reads a compact offset table,
// followed by lists of absolute addresses of three-float4 light records.
// Hash collisions only add distance tests. Deduplicate bucket membership
// per sphere so collisions can never double the emitted energy.
const RADIUS: f32 = 9.;
fn bucket(x: i32, y: i32, z: i32, mask: u32) -> usize {
    (((x as u32).wrapping_mul(73856093)
        ^ (y as u32).wrapping_mul(19349663)
        ^ (z as u32).wrapping_mul(83492791))
        & mask) as usize
}
fn pack_grid(
    lamps: &[LocalLight],
    origin: FloatingOrigin,
    h: &mut [u32],
    words: &mut u32,
    data: &mut Vec<u32>,
) -> Result<()> {
    let count = lamps.len() as u32;
    let size = (count * 8).next_power_of_two();
    let mut lists = vec![Vec::new(); size as usize];
    let base = allocate(words, count * 12)?;
    for (i, lamp) in lamps.iter().enumerate() {
        let pos = (lamp.center - origin.anchor.0).as_vec3();
        let tint = lamp.intensity;
        let address = base + i as u32 * 12;
        let radius = lamp.radius.max(1.0);
        data.extend(pos.extend(radius * radius).to_array().map(f32::to_bits));
        data.extend(tint.extend(1.).to_array().map(f32::to_bits));
        data.extend(
            lamp.half_axis
                .extend(lamp.housing_cutoff)
                .to_array()
                .map(f32::to_bits),
        );
        let margin = radius + lamp.half_axis.abs();
        let lo = ((pos - margin) / 16.).floor().as_ivec3();
        let hi = ((pos + margin) / 16.).floor().as_ivec3();
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let list = &mut lists[bucket(x, y, z, size - 1)];
                    if list.last() != Some(&address) {
                        list.push(address);
                    }
                }
            }
        }
    }
    h[34] = size;
    h[35] = allocate(words, size + 1)?;
    for list in &lists {
        data.push(allocate(words, list.len() as u32)?);
    }
    data.push(*words);
    data.extend(lists.into_iter().flatten());
    Ok(())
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
