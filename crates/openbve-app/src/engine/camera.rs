//! LibRender2/Camera/Camera.cs and OpenBVE/Game/World.cs. Camera inputs
//! advance in wall-clock seconds, even during accelerated simulation.
use super::{Action, Camera, Engine};
use anyhow::{Context, Result};
use glam::DVec3;
use openbve_formats::route::Point;
use openbve_formats::train::CarIndex;
use openbve_math::{Orientation64, Radians64, TrackDistance, rotate};
use openbve_render::Pose;
use openbve_sim::DriverMotion;

#[derive(Clone, Copy, Default)]
pub(crate) struct Motion {
    pub translation: DVec3,
    pub yaw: f64,
    pitch: f64,
    roll: f64,
    zoom: f64,
}

impl Motion {
    fn from_point(point: &Point) -> Self {
        let pose = &point.pose;
        Self {
            translation: pose.offset.extend(0.),
            yaw: pose.angles.x,
            pitch: -pose.angles.y,
            roll: -pose.angles.z,
            zoom: 0.,
        }
    }
    pub fn include(&mut self, action: Action, scale: f64) -> bool {
        match action {
            Action::Pan(x, y) => {
                self.yaw += f64::from(x) * scale;
                self.pitch += f64::from(y) * scale;
            }
            Action::Move(v) => self.translation += DVec3::from_array(v.map(f64::from)) * scale,
            Action::Roll(v) => self.roll += f64::from(v) * scale,
            Action::Zoom(v) => self.zoom += f64::from(v) * scale,
            _ => return false,
        }
        true
    }
}

// OpenBVE/Game/World.cs:269-324. Rotation around a point below the
// shoulders, then head yaw/pitch/roll. Local +pitch looks down and +roll
// tilts left, opposite to the corresponding OpenBVE alignment values.
fn seated_pose(pose: &mut Pose, view: Motion, body: DriverMotion) {
    const SHOULDER: f64 = 0.6;
    const HEAD: f64 = 0.1;
    let pitch = |pose: &mut Pose, radians: f64, radius: f64| {
        let f = &mut pose.orientation;
        let (sin, cos) = radians.sin_cos();
        pose.position.0 += (f.direction * sin + f.up * (cos - 1.)) * radius;
        f.direction = rotate(f.direction, f.side, Radians64(radians));
        f.up = rotate(f.up, f.side, Radians64(radians));
    };
    let roll = |pose: &mut Pose, radians: f64, radius: f64| {
        let f = &mut pose.orientation;
        let (sin, cos) = radians.sin_cos();
        pose.position.0 += (-f.side * sin + f.up * (cos - 1.)) * radius;
        f.up = rotate(f.up, f.direction, Radians64(radians));
        f.side = rotate(f.side, f.direction, Radians64(radians));
    };
    pitch(pose, -body.pitch, SHOULDER);
    roll(pose, -body.roll, SHOULDER);
    let f = &mut pose.orientation;
    let (sin, cos) = view.yaw.sin_cos();
    pose.position.0 += (f.side * sin + f.direction * (cos - 1.)) * HEAD;
    f.direction = rotate(f.direction, f.up, Radians64(view.yaw));
    f.side = rotate(f.side, f.up, Radians64(view.yaw));
    pitch(pose, view.pitch + 0.2 * body.pitch, HEAD);
    roll(pose, view.roll - 0.2 * body.roll, HEAD);
}

// OpenBVE/Game/World.cs:343-360. Rotate the final view in the
// driver's local frame without moving the head or the car.
fn interior_direction(pose: &mut Pose, [yaw, pitch, roll]: [f64; 3]) {
    if [yaw, pitch, roll] == [0.; 3] {
        return;
    }
    let frame = pose.orientation;
    let local = glam::DQuat::from_euler(glam::EulerRot::YXZ, yaw, -pitch, -roll);
    let axis = |v| frame.transform_vector(local * v);
    pose.orientation.direction = axis(DVec3::Z);
    pose.orientation.up = axis(DVec3::Y);
    pose.orientation.side = axis(DVec3::X);
}

// RouteManager2/CurrentRoute.ApplyPointOfInterest searches by distance,
// excluding the current point, even on unsorted routes.
fn next_point(points: &[Point], position: f64, previous: bool) -> Option<&Point> {
    let distance = |p: &Point| {
        if previous {
            position - p.position.0
        } else {
            p.position.0 - position
        }
    };
    points
        .iter()
        .filter(|p| distance(p) > 0.)
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

fn adjust(direction: f64, speed: &mut f64, elapsed: f64) -> f64 {
    if direction == 0. {
        let d = (0.025 + 5. * speed.abs()) * elapsed;
        *speed = speed.signum() * (speed.abs() - d).max(0.);
    } else {
        let d = (1.15 - 1. / (1. + 0.025 * speed.abs())) * elapsed;
        *speed = (*speed + direction * d).clamp(-direction.abs(), direction.abs());
    }
    *speed * elapsed
}

fn fly_zoom(distance: f64) -> f64 {
    let t = (distance / 600.).clamp(0., 1.);
    1. + 6. * (4. * t * (1. - t)).powi(4)
}

pub(super) fn track_anchor(train: &openbve_sim::Train) -> f64 {
    train
        .render(CarIndex(0), 1.)
        .map_or(train.position(), |head| head.position.0)
        - 10.
}

pub(super) struct Rig {
    saved: [Motion; 3],
    velocity: Motion,
    pub zoom: f64,
    pub transition: Option<(Pose, f64)>,
    interactive: bool,
}

impl Default for Rig {
    fn default() -> Self {
        // GameWindow.cs SavedExterior and SavedTrack. Pitch and roll here
        // use glam's positive rotations about +X and +Z.
        Self {
            saved: [
                Motion::default(),
                Motion {
                    translation: DVec3::new(-2.5, 1.5, -15.),
                    yaw: 0.3,
                    pitch: 0.2,
                    ..Motion::default()
                },
                Motion {
                    translation: DVec3::new(-3., 2.5, 0.),
                    yaw: 0.3,
                    ..Motion::default()
                },
            ],
            velocity: Motion::default(),
            zoom: 1.,
            transition: None,
            interactive: false,
        }
    }
}

impl Rig {
    fn alignment(&mut self, mode: Camera) -> &mut Motion {
        &mut self.saved[mode as usize]
    }

    fn stop(&mut self) {
        self.velocity = Motion::default();
        self.zoom = 1.;
        self.transition = None;
    }

    fn magnify(&mut self, multiplier: f64) {
        let fov = 45_f64.to_radians();
        self.zoom = (self.zoom * multiplier).clamp(fov / 1.5, fov / 0.001);
    }
}

impl Engine<'_> {
    // Express regression capture positions in car coordinates so that a
    // train's driver offset cannot move the lens through a wall.
    pub(super) fn capture_side(&mut self, view: &str) -> Result<()> {
        let train = self.train()?;
        let axles = train
            .cars()
            .get(self.car)
            .context("missing camera car")?
            .axle_offsets();
        let origin = train.specification().cab.position + DVec3::Z * (0.5 * (axles[0] + axles[1]));
        let (eye, yaw, pitch) = match view {
            "stickers" => (DVec3::new(-0.15, 2.64, 0.44), -108_f64, -10_f64),
            "saloon" => (DVec3::new(0.48, 2.75, 7.85), -176_f64, 0_f64),
            "carriage" => (DVec3::new(0., 2.68, 9.05), -90_f64, -12_f64),
            "door-detail" => (DVec3::new(-2.8, 2.88, -0.4), 90_f64, 0_f64),
            _ => (DVec3::new(-6.0, 2.6, -0.6), 85_f64, 3_f64),
        };
        self.rig.stop();
        *self.rig.alignment(Camera::Exterior) = Motion {
            translation: eye - origin,
            yaw: yaw.to_radians(),
            pitch: pitch.to_radians(),
            ..Motion::default()
        };
        self.rig.magnify(0.65);
        Ok(())
    }
    /// Replay an inspected eye position without moving the train. Store the
    /// offset in car coordinates so the camera keeps following the carriage.
    pub(super) fn inspect_view(&mut self, world: [f64; 3], yaw: f64, pitch: f64) -> Result<()> {
        let base = crate::scene::eye(
            &self.world,
            self.train()?,
            Camera::Exterior,
            self.car,
            self.anchor,
            self.remainder,
        )?;
        let basis = base.orientation;
        let local =
            |v: DVec3| DVec3::new(v.dot(basis.side), v.dot(basis.up), v.dot(basis.direction));
        let forward = glam::DQuat::from_euler(
            glam::EulerRot::YXZ,
            yaw.to_radians(),
            pitch.to_radians(),
            0.,
        ) * DVec3::Z;
        let ray = local(forward);
        *self.rig.alignment(Camera::Exterior) = Motion {
            translation: local(DVec3::from_array(world) - base.position.0),
            yaw: ray.x.atan2(ray.z),
            pitch: -ray.y.clamp(-1., 1.).asin(),
            ..Motion::default()
        };
        self.rig.transition = None;
        self.rig.zoom = 1.;
        Ok(())
    }
    pub fn offset_cab(&mut self, metres: f64) {
        self.cab_offset = metres;
        self.rig.alignment(Camera::Cab).translation.z = metres;
    }

    pub fn set_cab_view(&mut self, [yaw, pitch, zoom]: [f64; 3]) {
        let cab = self.rig.alignment(Camera::Cab);
        cab.yaw = yaw.to_radians();
        cab.pitch = pitch.to_radians();
        self.rig.zoom = zoom;
    }

    pub fn camera_motion(&mut self, motion: Motion, mouse: [f64; 2], dt: f64) -> Result<()> {
        self.rig.interactive = true;
        if self.ui.paused() {
            self.rig.velocity = Motion::default();
            return Ok(());
        }
        let interior = self.camera == Camera::Cab;
        let dat = self.train()?.specification();
        let half = dat.car.width.abs() * 0.5;
        let cab_x = dat.cab.position.x;
        let angular = if interior { 5. } else { 10. };
        let linear = if interior { 5. } else { 50. };
        let vel = &mut self.rig.velocity;
        let pos = &mut self.rig.saved[self.camera as usize];
        for i in 0..3 {
            let d = adjust(
                motion.translation[i].clamp(-1., 1.) * linear,
                &mut vel.translation[i],
                dt,
            );
            if i == 2 && self.camera == Camera::Track {
                self.anchor += d;
            } else {
                pos.translation[i] += d;
                if i == 0 && interior && self.restricted && d != 0. {
                    pos.translation.x = (pos.translation.x + cab_x).clamp(-half, half) - cab_x;
                }
            }
        }
        if !self.fly_by {
            // Raw mouse deltas are distances, independent of redraw rate.
            let scale = if interior { 0.002 } else { 0.006 };
            pos.yaw +=
                adjust(motion.yaw.clamp(-1., 1.) * angular, &mut vel.yaw, dt) + scale * mouse[0];
            pos.pitch += adjust(motion.pitch.clamp(-1., 1.) * angular, &mut vel.pitch, dt)
                + scale * mouse[1];
            pos.roll += adjust(motion.roll.clamp(-1., 1.) * angular, &mut vel.roll, dt);
        }
        let zoom = adjust(motion.zoom.clamp(-1., 1.) * 2., &mut vel.zoom, dt);
        self.rig.magnify(zoom.exp());
        if let Some((_, timer)) = &mut self.rig.transition {
            *timer += dt / self.transition_seconds;
            if *timer >= 1. {
                self.rig.transition = None;
            }
        }
        Ok(())
    }

    pub(super) fn camera_action(&mut self, action: Action) -> Result<()> {
        let train = self.train()?;
        let dat = train.specification();
        let head = train
            .render(CarIndex(0), 1.)
            .context("missing front car")?
            .position
            .0;
        // ProcessControls.Digital.cs only animates cab transitions at
        // the front or driver car. Other cars must not fly through the train.
        let cab_car = self.car == 0 || self.car == dat.cab.car.0;
        let transition = match action {
            Action::Camera(Camera::Cab) if self.camera == Camera::Exterior => {
                cab_car && self.ease_interior
            }
            Action::Camera(Camera::Exterior) if self.camera == Camera::Cab => {
                cab_car && self.ease_exterior
            }
            Action::Car(_) | Action::PointOfInterest | Action::PreviousPoint
                if self.camera == Camera::Exterior =>
            {
                self.ease_exterior
            }
            _ => false,
        };
        let start = if transition && self.rig.interactive {
            Some((self.camera_pose(train, self.remainder)?.0, 0.))
        } else {
            None
        };
        match action {
            Action::HeadOut(side) => {
                let x = f64::from(side) * (dat.car.width * 0.5 + 0.2) - dat.cab.position.x;
                self.camera = Camera::Cab;
                *self.rig.alignment(Camera::Cab) = Motion {
                    translation: DVec3::X * x,
                    yaw: std::f64::consts::PI,
                    ..Motion::default()
                };
            }
            Action::Camera(mode) => {
                self.lookahead =
                    mode == Camera::Cab && self.camera == Camera::Cab && !self.lookahead;
                self.camera = mode;
                self.rig.stop();
                self.fly_by = false;
                self.fly_zoom = false;
                self.rig.transition = start;
                return Ok(());
            }
            Action::ResetCamera => {
                if self.camera == Camera::Track {
                    self.anchor = if !self.fly_by {
                        head
                    } else if train.speed() >= 0. {
                        head + train.cars()[0].axle_offsets()[1] + 30. + 4. * train.speed()
                    } else {
                        let i = train.cars().len() - 1;
                        train
                            .render(CarIndex(i), 1.)
                            .context("missing last car")?
                            .position
                            .0
                            + train.cars()[i].axle_offsets()[0]
                            - 30.
                            + 4. * train.speed()
                    };
                }
                let view = self.rig.alignment(self.camera);
                let translation = if self.camera == Camera::Cab {
                    DVec3::ZERO
                } else {
                    view.translation
                };
                *view = Motion {
                    translation,
                    ..Motion::default()
                };
                self.rig.stop();
                return Ok(());
            }
            Action::FlyBy => {
                self.fly_zoom = self.fly_by && !self.fly_zoom;
                self.fly_by = true;
                self.lookahead = false;
                self.camera = Camera::Track;
                self.rig.stop();
                return Ok(());
            }
            Action::PointOfInterest | Action::PreviousPoint if self.camera != Camera::Exterior => {
                let pos = if self.camera == Camera::Track {
                    self.anchor
                } else {
                    train.position()
                };
                let Some(point) =
                    next_point(&self.route.points, pos, action == Action::PreviousPoint)
                else {
                    return Ok(());
                };
                self.anchor = point.position.0;
                *self.rig.alignment(Camera::Track) = Motion::from_point(point);
                if !point.text.is_empty() {
                    let seconds = 3. + 0.5 * (point.text.encode_utf16().count() as f64).sqrt();
                    self.ui.notice = Some((self.ui.elapsed + seconds, point.text.clone()));
                }
                self.camera = Camera::Track;
            }
            Action::Car(_) | Action::PointOfInterest | Action::PreviousPoint => {
                let delta = match action {
                    Action::Car(delta) => delta as isize,
                    Action::PreviousPoint => 1,
                    _ => -1,
                };
                let index = self
                    .car
                    .saturating_add_signed(delta)
                    .min(train.cars().len() - 1);
                if index == self.car {
                    return Ok(());
                }
                self.car = index;
                self.camera = Camera::Exterior;
            }
            Action::Zoom(delta) => {
                self.rig.magnify(1.1f64.powi(delta));
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.rig.stop();
        self.rig.transition = start;
        self.fly_by = false;
        self.fly_zoom = false;
        self.lookahead = false;
        Ok(())
    }

    pub(super) fn camera_pose(
        &self,
        train: &openbve_sim::Train,
        alpha: f64,
    ) -> Result<(Pose, f64)> {
        self.pose_for_mode(train, alpha, self.camera)
    }

    pub(super) fn pose_for_mode(
        &self,
        train: &openbve_sim::Train,
        alpha: f64,
        mode: Camera,
    ) -> Result<(Pose, f64)> {
        let mut pose = crate::scene::eye(&self.world, train, mode, self.car, self.anchor, alpha)?;
        let mut view = self.rig.saved[mode as usize];
        if self.lookahead && mode == Camera::Cab {
            let cab = train.specification().cab;
            let center = train
                .render(cab.car, alpha)
                .context("missing driver")?
                .position
                .0;
            let distance = 20. + 3. * (train.speed().max(0.).hypot(1.) - 1.);
            let ahead = self
                .world
                .track_at(center + distance)
                .follow(TrackDistance(center + distance), false)?
                .position;
            let direction =
                ahead.0 - pose.position.0 + pose.orientation.transform_vector(cab.position);
            // World.cs adds look-ahead to the head angles. Rotating the
            // car frame instead would turn the shoulder pivot with the track.
            if let Some(ray) = direction.try_normalize() {
                let x = ray.dot(pose.orientation.side);
                let y = ray.dot(pose.orientation.up);
                let z = ray.dot(pose.orientation.direction);
                if x * z != 0. {
                    view.yaw += x.atan2(z);
                }
                view.pitch -= y.clamp(-1., 1.).asin();
            }
        }
        pose.position.0 += pose.orientation.transform_vector(view.translation);
        let mut zoom = if mode == self.camera {
            self.rig.zoom
        } else {
            1.
        };
        if self.fly_by && mode == Camera::Track {
            let head = train
                .render(CarIndex(0), alpha)
                .context("missing front car")?
                .position;
            let (at, _) = self
                .world
                .track_at(head.0)
                .follow(head, false)?
                .banked_pose();
            let direction =
                at.0 + DVec3::Y * (train.specification().car.height * 0.75) - pose.position.0;
            if let Some(frame) = Orientation64::from_direction_up(direction, DVec3::Y) {
                pose.orientation = frame;
            }
            if self.fly_zoom {
                zoom = fly_zoom(direction.length());
            }
        } else {
            if mode == Camera::Cab && self.display.has_animated_cab() {
                seated_pose(
                    &mut pose,
                    view,
                    if self.cab_sway {
                        train.driver_motion(alpha)
                    } else {
                        DriverMotion::default()
                    },
                );
                interior_direction(&mut pose, self.display.cab_direction());
            } else {
                let local =
                    glam::DQuat::from_euler(glam::EulerRot::YXZ, view.yaw, view.pitch, view.roll);
                let rot = |a| pose.orientation.transform_vector(local * a);
                pose.orientation = Orientation64::from_direction_up(rot(DVec3::Z), rot(DVec3::Y))
                    .context("pan camera")?;
            }
            if mode == self.camera
                && let Some((from, timer)) = self.rig.transition
            {
                let weight = (1. - (timer * std::f64::consts::PI).cos()) * 0.5;
                pose.position.0 = from.position.0.lerp(pose.position.0, weight);
                if let Some(frame) = Orientation64::from_direction_up(
                    from.orientation
                        .direction
                        .lerp(pose.orientation.direction, weight),
                    from.orientation.up.lerp(pose.orientation.up, weight),
                ) {
                    pose.orientation = frame;
                }
            }
        }
        Ok((pose, zoom))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_interior_direction_rotates_in_place_in_the_drivers_frame() {
        let mut pose = Pose {
            position: openbve_math::WorldPos64(DVec3::new(1., 2., 4500.)),
            orientation: Orientation64::IDENTITY,
        };
        let original = pose.position.0;
        let quarter = std::f64::consts::FRAC_PI_2;
        interior_direction(&mut pose, [quarter, 0., 0.]);
        assert!(pose.orientation.direction.abs_diff_eq(DVec3::X, 1e-9));
        assert!(pose.orientation.side.abs_diff_eq(-DVec3::Z, 1e-9));
        interior_direction(&mut pose, [0., quarter, 0.]);
        assert!(pose.orientation.direction.abs_diff_eq(DVec3::Y, 1e-9));
        assert_eq!(pose.position.0, original);
    }

    #[test]
    fn shoulder_and_head_rotate_from_the_seat_without_moving_the_car() {
        let base = Pose {
            position: openbve_math::WorldPos64(DVec3::ZERO),
            orientation: Orientation64::IDENTITY,
        };
        let mut p = base;
        seated_pose(
            &mut p,
            Motion::default(),
            DriverMotion {
                pitch: 0.1,
                roll: 0.,
            },
        );
        assert!((p.orientation.direction.y - 0.08_f64.sin()).abs() < 1e-12);
        assert!(p.position.0.z < -0.05 && p.position.0.y < 0.);
        let mut p = base;
        seated_pose(
            &mut p,
            Motion::default(),
            DriverMotion {
                pitch: 0.,
                roll: 0.1,
            },
        );
        assert!((p.orientation.up.x - 0.12_f64.sin()).abs() < 1e-12);
        assert!(p.position.0.x > 0.06 && p.position.0.y < 0.);
        let mut p = base;
        seated_pose(
            &mut p,
            Motion {
                yaw: std::f64::consts::FRAC_PI_2,
                ..Default::default()
            },
            DriverMotion::default(),
        );
        assert!((p.position.0 - DVec3::new(0.1, 0., -0.1)).length() < 1e-12);
    }

    #[test]
    fn camera_point_honors_authored_placement_and_direction() -> anyhow::Result<()> {
        use openbve_formats::route::{Point, Pose, RailId};
        let point = |z| Point {
            position: TrackDistance(z),
            rail: RailId(0),
            pose: Pose {
                offset: glam::DVec2::new(2., 3.),
                angles: DVec3::new(0.3, -0.1, 0.4),
            },
            text: String::new(),
        };
        let points = [point(420.), point(300.), point(500.), point(410.)];
        let next = next_point(&points, 410., false).context("missing point")?;
        assert_eq!(next.position.0, 420.);
        let view = Motion::from_point(next);
        assert_eq!(view.translation, DVec3::new(2., 3., 0.));
        assert_eq!([view.yaw, view.pitch, view.roll], [0.3, 0.1, -0.4]);
        assert_eq!(
            next_point(&points, 410., true).map(|p| p.position.0),
            Some(300.)
        );
        assert!(next_point(&points, 300., true).is_none());
        Ok(())
    }

    #[test]
    fn alignment_uses_reference_acceleration_and_friction() {
        let mut speed = 0.;
        assert!((adjust(5., &mut speed, 0.1) - 0.0075).abs() < 1e-10);
        assert!((adjust(0., &mut speed, 0.1) - 0.0035).abs() < 1e-10);
        for _ in 0..100 {
            adjust(0., &mut speed, 0.1);
        }
        assert_eq!(speed, 0.);
    }

    #[test]
    fn fly_by_magnification_peaks_at_three_hundred_metres() {
        assert_eq!(fly_zoom(0.), 1.);
        assert_eq!(fly_zoom(300.), 7.);
        assert_eq!(fly_zoom(601.), 1.);
    }

    #[test]
    fn switching_preserves_translation_but_resets_zoom_and_velocity() {
        let mut rig = Rig::default();
        rig.alignment(Camera::Cab).translation.y = 0.3;
        rig.zoom = 3.;
        rig.velocity.pitch = 2.;
        rig.stop();
        assert_eq!(rig.zoom, 1.);
        assert_eq!(rig.velocity.pitch, 0.);
        assert_eq!(
            rig.alignment(Camera::Exterior).translation,
            DVec3::new(-2.5, 1.5, -15.)
        );
        assert_eq!(rig.alignment(Camera::Cab).translation.y, 0.3);
    }
}
