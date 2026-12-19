//! CsvRwRouteParser.ApplyRouteData, PointSoundEvent and TrainBase.Physics.
use super::*;
use openbve_formats::route::RailId;

fn point_positions(route: &Route, id: RailId) -> Vec<f64> {
    let mut positions = Vec::new();
    let mut switches = BTreeMap::new();
    let config = &route.settings.config;
    for event in &route.events {
        if let Event::Switch { rail, other, .. } = event.kind
            && (rail == id || other == id)
        {
            // An explicit switch replaces the intersection on both tracks,
            // but only the first track receives PointSoundEvent.
            let block = (event.position.0 / config.interval.0).round() as usize;
            *switches.entry(block).or_insert(false) |= rail == id;
        }
    }
    for (index, block) in route.blocks.iter().enumerate() {
        let number = index + config.first_block.0;
        let position = number as f64 * config.interval.0;
        if let Some(&owns) = switches.get(&number) {
            if owns {
                positions.push(position);
            }
            continue;
        }
        let Some(next) = route.blocks.get(index + 1) else {
            break;
        };
        let Some(from) = block.rails.get(&id).filter(|r| r.active) else {
            continue;
        };
        let Some(to) = next.rails.get(&id) else {
            continue;
        };
        if block.rails.iter().any(|(key, rail)| {
            let Some(end) = next.rails.get(key) else {
                return false;
            };
            let a = rail.joint.start - from.joint.start;
            let b = end.joint.end - to.joint.end;
            // Math.Sign(0) is zero, unlike f64::signum.
            rail.active && a.x.partial_cmp(&0.) != b.x.partial_cmp(&0.) && a.y * b.y <= 0.
        }) {
            positions.push(position);
        }
    }
    positions
}

fn crossed(points: &[f64], old: f64, new: f64) -> bool {
    if old < new {
        points
            .get(points.partition_point(|p| *p <= old))
            .is_some_and(|p| *p <= new)
    } else {
        points
            .get(points.partition_point(|p| *p < new))
            .is_some_and(|p| *p < old)
    }
}

#[derive(Default)]
pub(super) struct Points {
    positions: BTreeMap<RailId, Vec<f64>>,
    pub(super) cars: Vec<PointCar>,
}

#[derive(Default)]
pub(super) struct PointCar {
    previous: Option<(RailId, f64)>,
    voices: Vec<(VoiceId, Playback)>,
}

impl PointCar {
    pub(super) fn stop(self, mixer: &mut Mixer) {
        for (id, _) in self.voices {
            mixer.stop(id);
        }
    }
    pub(super) fn move_voices(&mut self, mixer: &mut Mixer, emitter: Emitter) {
        self.voices.retain(|&(id, playback)| {
            if !mixer.is_playing(id) {
                return false;
            }
            mixer.update(id, emitter, playback);
            true
        });
    }
    pub(super) fn push(&mut self, id: VoiceId, playback: Playback) {
        self.voices.push((id, playback));
    }
}

impl Points {
    pub(super) fn front(
        &mut self,
        route: &Route,
        car: usize,
        rail: RailId,
        position: f64,
    ) -> (&mut PointCar, bool) {
        if self.cars.len() <= car {
            self.cars.resize_with(car + 1, PointCar::default);
        }
        let state = &mut self.cars[car];
        let Some((old_rail, old)) = state.previous.replace((rail, position)) else {
            return (state, false);
        };
        let points = self
            .positions
            .entry(old_rail)
            .or_insert_with(|| point_positions(route, old_rail));
        (state, crossed(points, old, position))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_intersection_uses_incoming_end_and_switch_owns_its_point_sound() -> Result<()> {
        let route = openbve_formats::route::parse_route(
            Path::new("points.csv"),
            "With Track\n0,.RailStart 1;-2;0\n25,.Rail 1;2;0\n50,.Rail 1;0;0,.Switch 0;1;0\n75,.RailEnd 1;2;0\n100,.RailStart 2;-2;3\n125,.RailEnd 2;2;3\n150,.Limit 50",
            1,
        )?;
        let main = point_positions(&route, RailId(0));
        assert_eq!(main, [0., 25., 50.]);
        assert_eq!(point_positions(&route, RailId(1)), [0., 25.]);
        assert!(point_positions(&route, RailId(2)).is_empty());
        assert!(crossed(&main, 24., 25.));
        assert!(!crossed(&main, 25., 26.));
        assert!(crossed(&main, 26., 25.));
        assert!(!crossed(&main, 25., 24.));
        Ok(())
    }

    #[test]
    fn front_axle_crossing_mixes_once_and_station_jump_resets_it() -> Result<()> {
        let route = openbve_formats::route::parse_route(
            Path::new("switch.csv"),
            "With Track\n0,.RailStart 1;4;0\n100,.Switch 0;1;0\n300,.Limit 50",
            1,
        )?;
        let mut scene = Soundscape::new(None)?;
        scene
            .clips
            .insert(Sound::Joint(0), Clip::mono(RATE, vec![0.5; BLOCK * 4])?);
        let train = |pos| -> Result<Train> {
            let mut dat = crate::demo_train()?;
            dat.car.motors = 1;
            dat.car.trailers = 0;
            Ok(Train::new(dat, pos, 10.)?)
        };
        let ear = route.track.follow(TrackDistance(100.), false)?.position.0;
        scene.tick(&train(99.)?, &route, ear)?;
        assert_eq!(scene.peak, 0.);
        scene.tick(&train(110.)?, &route, ear)?;
        assert!(scene.peak > 0.);
        scene.tick(&train(111.)?, &route, ear)?;
        assert_eq!(scene.mixer.voices(), 1);
        scene.reset_announcements();
        scene.tick(&train(90.)?, &route, ear)?;
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }
}
