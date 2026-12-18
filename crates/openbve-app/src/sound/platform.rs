//! TrainManager/Train/Station.cs, Station.Stop.cs and Route.CsvRw Sound.Create.
use super::*;
use openbve_formats::route::Side;

struct Point {
    clip: Clip,
    emitter: Emitter,
    file: String,
}

struct Stop {
    name: String,
    arrival: Option<Point>,
    departure: Option<Point>,
}

#[derive(Default)]
pub(super) struct Platform {
    stops: Vec<Stop>,
    ambient: Vec<(Point, Option<VoiceId>)>,
    playing: Vec<VoiceId>,
    boarding: Option<usize>,
    countdown: Option<f64>,
    log: bool,
}

impl Platform {
    pub(super) fn load(
        route: &Route,
        mut decode: impl FnMut(&str) -> Option<Clip>,
        log: bool,
    ) -> Result<Self> {
        let mut pa = Self {
            log,
            ..Default::default()
        };
        for station in &route.stations {
            let stop = station.stops.last();
            let pose = route
                .track
                .follow(stop.map_or(station.position, |s| s.position), false)?;
            let side = match station.doors {
                Side::Left => -5.,
                Side::Right => 5.,
                _ => 0.,
            };
            let position = pose.position.0
                + side * pose.orientation.side
                + pose.orientation.up * if stop.is_some() { 2. } else { 3. };
            let mut point = |file: &str, radius| {
                decode(file).map(|clip| Point {
                    clip,
                    emitter: Emitter {
                        position,
                        radius,
                        ..Default::default()
                    },
                    file: file.to_owned(),
                })
            };
            pa.stops.push(Stop {
                name: station.name.clone(),
                // RouteBuilder writes a literal zero for missing arrivals.
                arrival: if station.arrival_sound == "0" {
                    None
                } else {
                    point(&station.arrival_sound, station.arrival_radius)
                },
                departure: point(&station.departure_sound, station.departure_radius),
            });
        }
        for event in &route.events {
            if let Event::Sound {
                file,
                offset,
                doppler: true,
                ..
            } = &event.kind
                && let Some(clip) = decode(file)
            {
                let p = route.track.follow(event.position, false)?;
                let position =
                    p.position.0 + offset.x * p.orientation.side + offset.y * p.orientation.up;
                pa.ambient.push((
                    Point {
                        file: file.clone(),
                        clip,
                        emitter: Emitter {
                            position,
                            ..Default::default()
                        },
                    },
                    None,
                ));
            }
        }
        Ok(pa)
    }

    pub(super) fn reset(&mut self, mixer: &mut Mixer) {
        self.boarding = None;
        self.countdown = None;
        for id in self.playing.drain(..) {
            mixer.stop(id);
        }
        for (_, voice) in &mut self.ambient {
            if let Some(id) = voice.take() {
                mixer.stop(id);
            }
        }
    }

    pub(super) fn tick(
        &mut self,
        mixer: &mut Mixer,
        state: Option<(usize, f64)>,
        time: f64,
        ear: DVec3,
    ) {
        for (point, voice) in &mut self.ambient {
            // Limit distant work without mixing a whole route
            // of continuous background loops at once.
            if ear.distance_squared(point.emitter.position) <= (point.emitter.radius * 16.).powi(2)
            {
                voice.get_or_insert_with(|| {
                    mixer.play(point.clip.clone(), point.emitter, Playback::default(), true)
                });
            } else if let Some(id) = voice.take() {
                mixer.stop(id);
            }
        }
        self.playing.retain(|&id| mixer.is_playing(id));
        let Some((station, departure)) = state else {
            return;
        };
        let Some(stop) = self.stops.get(station) else {
            return;
        };
        let mut play = |point: &Point, kind: &str| {
            if self.log {
                eprintln!(
                    "PA {} {kind} at {time:.4} s {} duration={:.4} s",
                    stop.name,
                    point.file,
                    point.clip.duration_seconds()
                );
            }
            self.playing.push(mixer.play(
                point.clip.clone(),
                point.emitter,
                Playback::default(),
                false,
            ));
        };
        if self.boarding.replace(station) != Some(station) {
            if let Some(point) = &stop.arrival {
                play(point, "arrival");
            }
            self.countdown = stop
                .departure
                .as_ref()
                .map(|p| departure - p.clip.duration_seconds());
            // Station.cs enters the boarding branch on the next tick.
            return;
        }
        if self.countdown.is_some_and(|start| time >= start)
            && let Some(point) = &stop.departure
        {
            play(point, "departure");
            self.countdown = None;
        }
    }
}

impl Soundscape {
    pub fn platform_tick(&mut self, train: &Train, time: f64, ear: DVec3) {
        self.platform
            .tick(&mut self.mixer, train.boarding_clock(), time, ear);
    }
}
