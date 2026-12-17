//! Route.CsvRw/Structures/Miscellaneous/Sound.cs and RouteManager2/Events/Sound.cs.
use super::*;
use openbve_formats::route::RailId;

struct Cue {
    at: f64,
    clip: Clip,
    speed: f64,
    all: bool,
    played: bool,
    file: String,
}

#[derive(Default)]
struct Car {
    previous: Option<[f64; 2]>,
    voices: Vec<(VoiceId, Playback)>,
}

#[derive(Default)]
pub(super) struct Announcements {
    cues: Vec<Cue>,
    cars: Vec<Car>,
    log: bool,
}

impl Soundscape {
    pub fn load_announcements(&mut self, route: &Route, path: &Path) -> Result<()> {
        self.mic.load(route)?;
        let path = std::path::absolute(path)?;
        let folder = path.parent().context("route folder")?;
        let root = folder
            .ancestors()
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Railway"))
            })
            .and_then(|p| openbve_formats::vfs::combine_directory(p, "Sound").ok())
            .map(|p| p.0)
            .filter(|p| p.is_dir());
        let vfs = AssetVfs::new(root.as_deref().unwrap_or(folder))?;
        let mut decoded = BTreeMap::new();
        self.pa.log = std::env::var_os("OPENBVE_PAGE_PROFILE").is_some();
        for event in &route.events {
            // Player followers currently run on the primary rail only.
            let Event::Sound {
                rail: RailId(0),
                file,
                speed,
                all,
                doppler: false,
                ..
            } = &event.kind
            else {
                continue;
            };
            let clip = decoded.entry(file).or_insert_with(|| {
                let load = || -> Result<Clip> {
                    let file = vfs.file(Path::new("."), file)?.0;
                    Ok(Clip::decode(fs::read(file)?)?)
                };
                match load() {
                    Ok(clip) => Some(clip),
                    Err(e) => {
                        self.report.missing.push(file.clone());
                        eprintln!("Skipping announcement {file}: {e}");
                        None
                    }
                }
            });
            if let Some(clip) = clip {
                self.pa.cues.push(Cue {
                    at: event.position.0,
                    clip: clip.clone(),
                    speed: *speed,
                    all: *all,
                    played: false,
                    file: file.clone(),
                });
            }
        }
        self.pa.cues.sort_by(|a, b| a.at.total_cmp(&b.at));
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
    pub(super) fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub(super) fn tick(
        &mut self,
        mixer: &mut Mixer,
        index: usize,
        axles: [f64; 2],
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
        let Some(previous) = car.previous.replace(axles) else {
            return;
        };
        for axle in [1, 0] {
            let (a, b) = (previous[axle], axles[axle]);
            if a == b {
                continue;
            }
            let first = self.cues.partition_point(|cue| cue.at < a.min(b));
            for cue in self.cues[first..]
                .iter_mut()
                .take_while(|cue| cue.at <= a.max(b))
            {
                if cue.at == a || cue.played {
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
            s.pa.tick(&mut s.mixer, index, [z - 15., z], Emitter::default(), 20.)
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
