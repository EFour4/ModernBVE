//! Route.CsvRw/Structures/Miscellaneous/Sound.cs and RouteManager2/Events/Sound.cs.
use super::*;
use openbve_formats::route::RailId;

struct HornCue {
    at: f64,
    horn: Horn,
    once: bool,
    played: bool,
}

struct Cue {
    rail: RailId,
    at: f64,
    clip: Clip,
    speed: f64,
    all: bool,
    played: bool,
    file: String,
}

#[derive(Default)]
struct Car {
    previous: Option<[(f64, RailId); 2]>,
    voices: Vec<(VoiceId, Playback)>,
}

#[derive(Default)]
pub(super) struct Announcements {
    cues: Vec<Cue>,
    horns: Vec<HornCue>,
    driver_front: Option<(f64, RailId)>,
    cars: Vec<Car>,
    log: bool,
}

impl Soundscape {
    pub fn load_announcements(&mut self, route: &Route, path: &Path) -> Result<()> {
        self.cab.route(route);
        self.mic.load(route)?;
        let path = std::path::absolute(path)?;
        let folder = path.parent().context("route folder")?;
        let railway = folder.ancestors().find(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("Railway"))
        });
        let root = railway
            .and_then(|p| openbve_formats::vfs::combine_directory(p, "Sound").ok())
            .map(|p| p.0)
            .filter(|p| p.is_dir());
        let vfs = AssetVfs::new(root.as_deref().unwrap_or(folder))?;
        let mut decoded = BTreeMap::<String, Option<Clip>>::new();
        self.pa.log = std::env::var_os("OPENBVE_PAGE_PROFILE").is_some();
        let package = AssetVfs::new(railway.unwrap_or(folder))?;
        let mut decode = |file: &str| -> Option<Clip> {
            if file.is_empty() {
                return None;
            }
            if let Some(clip) = decoded.get(file) {
                return clip.clone();
            }
            let load = || -> Result<Clip> {
                // StationXML resolves against its own directory. Recheck the
                // package boundary even for a pre-resolved absolute path.
                let path = Path::new(file);
                let asset = if path.is_absolute() {
                    package.file(
                        path.parent().context("station directory")?,
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .context("station sound")?,
                    )?
                } else {
                    vfs.file(Path::new("."), file)?
                };
                Ok(Clip::decode(fs::read(asset.0)?)?)
            };
            let clip = match load() {
                Ok(clip) => Some(clip),
                Err(error) => {
                    self.report.missing.push(file.to_owned());
                    eprintln!("Skipping announcement {file}: {error}");
                    None
                }
            };
            decoded.insert(file.to_owned(), clip.clone());
            clip
        };
        self.platform = platform::Platform::load(route, &mut decode, self.pa.log)?;
        for event in &route.events {
            if let Event::Horn { kind, once, .. } = event.kind {
                // Track.HornBlow uses zero-based car slots, unlike plugin Horn.
                let horn = match kind {
                    0 => Horn::Primary,
                    1 => Horn::Secondary,
                    2 => Horn::Music,
                    _ => continue,
                };
                self.pa.horns.push(HornCue {
                    at: event.position.0,
                    horn,
                    once,
                    played: false,
                });
            }
            let Event::Sound {
                rail,
                file,
                speed,
                all,
                doppler: false,
                ..
            } = &event.kind
            else {
                continue;
            };
            if let Some(clip) = decode(file) {
                self.pa.cues.push(Cue {
                    rail: *rail,
                    at: event.position.0,
                    clip,
                    speed: *speed,
                    all: *all,
                    played: false,
                    file: file.clone(),
                });
            }
        }
        self.pa.cues.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.load_traffic(route);
        if self.pa.log {
            eprintln!(
                "Route announcements: {} cues, {} clips",
                self.pa.cues.len(),
                decoded.values().flatten().count()
            );
        }
        Ok(())
    }

    pub fn reset_announcements(&mut self) {
        for car in self.points.cars.drain(..) {
            car.stop(&mut self.mixer);
        }
        for mut audio in self.cars.drain(..) {
            audio.stop(&mut self.mixer);
        }
        for id in self.door_voices.drain(..).flatten().flatten() {
            self.mixer.stop(id);
        }
        self.cab.reset(&mut self.mixer);
        self.platform.reset(&mut self.mixer);
        self.traffic.reset(&mut self.mixer);
        self.world.reset(&mut self.mixer);
        self.commands.clear();
        for slot in self.ats.values_mut() {
            slot.update(&mut self.mixer, Emitter::default(), -10000);
        }
        self.pa.driver_front = None;
        for car in self.pa.cars.drain(..) {
            for (voice, _) in car.voices {
                self.mixer.stop(voice);
            }
        }
        for cue in &mut self.pa.cues {
            cue.played = false;
        }
    }
}

impl Announcements {
    pub(super) fn detach(&mut self, removed: std::ops::Range<usize>, mixer: &mut Mixer) {
        if self.cars.len() >= removed.end {
            for car in self.cars.drain(removed) {
                for (voice, _) in car.voices {
                    mixer.stop(voice);
                }
            }
        }
    }

    pub(super) fn horn_tick(
        &mut self,
        front: f64,
        rail: RailId,
        horns: &mut [HornSound],
        mixer: &mut Mixer,
    ) {
        let Some((old, track)) = self.driver_front.replace((front, rail)) else {
            return;
        };
        if track != RailId(0) || old == front {
            return;
        }
        for cue in &mut self.horns {
            if !cue.played && cue.at != old && (old.min(front)..=old.max(front)).contains(&cue.at) {
                if let Some(horn) = horns.iter_mut().find(|h| h.kind == cue.horn) {
                    horn.trigger(mixer, true);
                    horn.trigger(mixer, false);
                }
                cue.played = cue.once;
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub(super) fn tick(
        &mut self,
        mixer: &mut Mixer,
        index: usize,
        axles: [f64; 2],
        rails: [RailId; 2],
        emitter: Emitter,
        speed: f64,
    ) {
        if self.cars.len() <= index {
            self.cars.resize_with(index + 1, Car::default);
        }
        let last = index + 1 == self.cars.len();
        let car = &mut self.cars[index];
        car.voices.retain(|&(id, playback)| {
            if !mixer.is_playing(id) {
                return false;
            }
            mixer.update(id, emitter, playback);
            true
        });
        let Some(previous) = car
            .previous
            .replace([(axles[0], rails[0]), (axles[1], rails[1])])
        else {
            return;
        };
        for axle in [1, 0] {
            let ((a, rail), b) = (previous[axle], axles[axle]);
            if a == b {
                continue;
            }
            let first = self.cues.partition_point(|cue| cue.at < a.min(b));
            for cue in self.cues[first..]
                .iter_mut()
                .take_while(|cue| cue.at <= a.max(b))
            {
                if cue.rail != rail || cue.at == a || cue.played {
                    continue;
                }
                if cue.all && axle == 0 {
                    if last {
                        cue.played = cue.speed == 0.;
                    }
                    continue;
                }
                if cue.speed == 0. {
                    // Static AnnounceAll fires once on each car's leading axle.
                    // Finish it on the final car, never on the first one.
                    cue.played = !cue.all;
                }
                let pitch = if cue.speed == 0. {
                    1.
                } else {
                    speed.abs() / cue.speed
                };
                if pitch < 0.2 {
                    continue;
                }
                let playback = Playback {
                    pitch,
                    gain: (pitch * 2.).min(1.),
                };
                let id = mixer.play(cue.clip.clone(), emitter, playback, false);
                car.voices.push((id, playback));
                if self.log {
                    eprintln!("PA {} m {} car={index}", cue.at, cue.file);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rail_announce_uses_the_crossing_axle_and_respects_turnouts() -> Result<()> {
        let folder = tempfile::tempdir()?;
        fs::write(
            folder.path().join("bell.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        let path = folder.path().join("test.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "With Track\n0,.RailStart 1;4;0\n100,.RailAnnounce 1;bell.wav\n150,.RailAnnounceAll 1;bell.wav\n200,.Limit 80",
            1,
        )?;
        let mut s = Soundscape::new(None)?;
        s.load_announcements(&route, &path)?;
        let mut tick = |z, rails| {
            s.pa.tick(
                &mut s.mixer,
                0,
                [z - 15., z],
                rails,
                Emitter::default(),
                12.,
            );
            s.mixer.voices()
        };
        assert_eq!(tick(95., [RailId(0); 2]), 0);
        assert_eq!(tick(101., [RailId(0); 2]), 0);
        assert_eq!(tick(102., [RailId(1); 2]), 0);
        assert_eq!(tick(116., [RailId(1); 2]), 1);
        assert_eq!(tick(151., [RailId(1); 2]), 2);
        assert_eq!(tick(170., [RailId(1); 2]), 2);
        Ok(())
    }

    #[test]
    fn driver_front_axle_blows_a_once_only_horn_on_the_main_rail() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(
            root.path().join("Klaxon1.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        let path = root.path().join("test.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "With Track\n0,.Pitch 0\n100,.HornBlow 1;-1;1\n200,.Limit 80",
            1,
        )?;
        let mut s = Soundscape::new(Some(root.path()))?;
        s.load_announcements(&route, &path)?;
        let ear = route.track.follow(TrackDistance(100.), false)?.position.0;
        for (pos, audible) in [(95., false), (110., true), (90., false)] {
            let train = Train::new(crate::demo_train()?, pos, 10.)?;
            s.peak = 0.;
            s.tick(&train, &route, ear)?;
            assert_eq!(s.peak > 0., audible);
            for _ in 0..20 {
                s.tick(&train, &route, ear)?;
            }
        }
        Ok(())
    }

    #[test]
    fn route_pa_follows_axles_and_resets_on_jump() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path().join("Railway/Sound/tml");
        fs::create_dir_all(&folder)?;
        fs::write(
            folder.join("SIH.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        let path = root.path().join("Railway/Route/test.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "With Track\n0,.Pitch 0\n2200,.Announce tml\\sih.wav\n2225,.AnnounceAll tml\\sih.wav\n2300,.Pitch 0",
            1,
        )?;
        let mut s = Soundscape::new(None)?;
        s.load_announcements(&route, &path)?;
        assert_eq!(s.pa.cues.len(), 2);
        let cross = |s: &mut Soundscape, index, z| {
            s.pa.tick(
                &mut s.mixer,
                index,
                [z - 15., z],
                [RailId(0); 2],
                Emitter::default(),
                20.,
            )
        };
        cross(&mut s, 0, 2199.);
        cross(&mut s, 1, 2179.);
        assert_eq!(s.mixer.voices(), 0);
        cross(&mut s, 0, 2200.);
        cross(&mut s, 0, 2221.);
        cross(&mut s, 1, 2201.);
        assert_eq!(s.mixer.voices(), 1);
        let mut samples = [[0.; 2]; BLOCK];
        s.mixer.render(Listener::default(), &mut samples);
        assert!(samples.iter().flatten().any(|sample| sample.abs() > 0.001));
        cross(&mut s, 0, 2226.);
        cross(&mut s, 1, 2226.);
        // The first clip is still playing alongside both car voices.
        assert_eq!(s.mixer.voices(), 3);
        s.reset_announcements();
        cross(&mut s, 0, 2201.);
        assert_eq!(s.mixer.voices(), 0);
        cross(&mut s, 0, 2199.);
        assert_eq!(s.mixer.voices(), 1);
        Ok(())
    }

    #[test]
    fn installed_route_pa_reaches_the_mixer() -> Result<()> {
        let Some(path) = std::env::var_os("OPENBVE_TEST_PA_ROUTE") else {
            return Ok(());
        };
        let path = Path::new(&path);
        let route = openbve_formats::route::read_route(path, None, 1)?;
        let mut s = Soundscape::new(None)?;
        s.load_announcements(&route, path)?;
        anyhow::ensure!(!s.pa.is_empty(), "no route PA clips");
        anyhow::ensure!(
            s.report.missing.is_empty(),
            "missing {:?}",
            s.report.missing
        );
        let mut block = [[0.; 2]; BLOCK];
        let mut audible = 0;
        for cue in &s.pa.cues {
            let mut mixer = Mixer::new(RATE)?;
            mixer.play(
                cue.clip.clone(),
                Emitter::default(),
                Playback::default(),
                false,
            );
            let mut peak = 0f32;
            while mixer.voices() != 0 {
                mixer.render(Listener::default(), &mut block);
                peak = block.iter().flatten().fold(peak, |v, s| v.max(s.abs()));
            }
            anyhow::ensure!(peak > 0.001, "silent PA {}", cue.file);
            audible += 1;
        }
        eprintln!("{audible} audible route PA cues");
        Ok(())
    }
}
