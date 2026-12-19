//! TrainManager/Handles, Power/Breaker, SafetySystems/{PilotLamp,PassAlarm}.
use super::*;
use openbve_formats::{
    cab::SoundGroup::{Brake, BrakeHandle, Breaker, MasterController, Others, PilotLamp, Reverser},
    route::RailId,
    train::{BrakeSystem, PassAlarm},
};
use openbve_sim::{Controls, Direction};

type Key = (SoundGroup, &'static str);
const HALT: Key = (Others, "halt");

#[derive(Default)]
pub(super) struct Cab {
    files: BTreeMap<Key, (Clip, f64)>,
    bve2: bool,
    pending: Vec<Key>,
    voices: Vec<(Key, VoiceId)>,
    driver: Option<Controls>,
    breaker: bool,
    open: bool,
    alarms: Vec<(f64, bool)>,
    ends: Vec<f64>,
    previous: [Option<(f64, RailId)>; 2],
}

impl Cab {
    pub(super) fn load(
        &mut self,
        cfg: &openbve_formats::cab::SoundBank,
        mut decode: impl FnMut(&str, bool) -> Result<Option<Clip>>,
    ) -> Result<()> {
        self.bve2 = cfg.bve2;
        for (group, keys) in [
            (MasterController, "up down downfast min max"),
            (BrakeHandle, "apply applyfast release releasefast min max"),
            (Brake, "emergency emergencyrelease bpdecomp"),
            (Reverser, "on off"),
            (Breaker, "on off"),
            (PilotLamp, "on off"),
            (Others, "halt"),
        ] {
            for key in keys.split_whitespace() {
                if let Some(name) = cfg.file(group, key)
                    && let Some(clip) = decode(name, !cfg.bve2)?
                {
                    self.files
                        .insert((group, key), (clip, cfg.radius(group, key)));
                }
            }
        }
        Ok(())
    }

    pub(super) fn route(&mut self, route: &Route) {
        self.alarms.clear();
        self.ends.clear();
        for event in &route.events {
            match event.kind {
                Event::PassAlarm => self.alarms.push((event.position.0, false)),
                Event::StationEnd(_) => self.ends.push(event.position.0),
                _ => {}
            }
        }
    }

    fn queue(&mut self, key: Key) {
        if self.files.contains_key(&key) {
            self.pending.push(key);
        }
    }

    fn pilot(&mut self, open: bool) {
        if self.open != open {
            self.queue((PilotLamp, if open { "off" } else { "on" }));
            self.open = open;
        }
    }

    fn change(&mut self, old: Controls, new: Controls, max: u32, air: bool) {
        if old.power != new.power {
            let key = if new.power == 0 {
                "min"
            } else if new.power < old.power {
                if old.power - new.power > 2
                    && self.files.contains_key(&(MasterController, "downfast"))
                {
                    "downfast"
                } else {
                    "down"
                }
            } else if new.power >= max {
                "max"
            } else {
                "up"
            };
            self.queue((MasterController, key));
        }
        if old.brake != new.brake {
            let release = new.brake < old.brake;
            if (air && new.brake == 2) || (!air && release) {
                self.queue((Brake, "bpdecomp"));
            }
            let (key, fast) = if release {
                ("release", "releasefast")
            } else {
                ("apply", "applyfast")
            };
            let key = if new.brake == 0 {
                "min"
            } else if old.brake.abs_diff(new.brake) > 2
                && self.files.contains_key(&(BrakeHandle, fast))
            {
                fast
            } else {
                key
            };
            self.queue((BrakeHandle, key));
        }
        if old.emergency != new.emergency {
            if new.emergency {
                self.queue((BrakeHandle, "max"));
            }
            self.queue((
                Brake,
                if new.emergency {
                    "emergency"
                } else {
                    "emergencyrelease"
                },
            ));
        }
        if (old.direction == Direction::Neutral) != (new.direction == Direction::Neutral) {
            self.queue((
                Reverser,
                if new.direction == Direction::Neutral {
                    "off"
                } else {
                    "on"
                },
            ));
        }
    }

    pub(super) fn axle(
        &mut self,
        mixer: &mut Mixer,
        t: &Train,
        i: usize,
        positions: [f64; 2],
        rails: [RailId; 2],
    ) {
        if self.alarms.is_empty() || t.specification().devices.pass_alarm == PassAlarm::None {
            return;
        }
        if i == 0
            && let Some((old, RailId(0))) = self.previous[1].replace((positions[1], rails[1]))
            && positions[1] > old
        {
            let first = self.alarms.partition_point(|(z, _)| *z <= old);
            let mut trigger = false;
            for (z, played) in &mut self.alarms[first..] {
                if *z > positions[1] {
                    break;
                }
                trigger |= !*played;
                *played = true;
            }
            if trigger
                && !self
                    .voices
                    .iter()
                    .any(|&(k, id)| k == HALT && mixer.is_playing(id))
            {
                self.queue(HALT);
            }
        }
        if i + 1 == t.cars().len()
            && let Some((old, RailId(0))) = self.previous[0].replace((positions[0], rails[0]))
            && self
                .ends
                .get(self.ends.partition_point(|z| *z <= old))
                .is_some_and(|z| *z <= positions[0])
        {
            self.halt(mixer);
        }
    }

    fn halt(&mut self, mixer: &mut Mixer) {
        self.pending.retain(|k| *k != HALT);
        self.voices.retain(|&(k, id)| {
            if k == HALT {
                mixer.stop(id);
            }
            k != HALT
        });
    }

    pub(super) fn reset(&mut self, mixer: &mut Mixer) {
        self.pending.clear();
        for (_, id) in self.voices.drain(..) {
            mixer.stop(id);
        }
        for (_, played) in &mut self.alarms {
            *played = false;
        }
        self.previous = [None; 2];
        self.driver = None;
        self.breaker = false;
        self.open = false;
    }

    pub(super) fn mix(
        &mut self,
        mixer: &mut Mixer,
        t: &Train,
        center: &TrackFollower,
        velocity: DVec3,
    ) {
        if self.files.is_empty() {
            return;
        }
        self.pilot(t.doors.fraction().iter().any(|v| *v > 0.));
        if t.boarding_clock().is_some() {
            self.halt(mixer);
        }
        let spec = t.specification();
        let [x, y, z] = spec.cab.position.to_array();
        let files = &self.files;
        let bve2 = self.bve2;
        let emitter = |(group, key): Key, radius| {
            let offset = match group {
                SoundGroup::Brake => DVec3::ZERO,
                _ if bve2 && (group == PilotLamp || (group, key) == HALT) => {
                    DVec3::new(-x, y, z - 0.5)
                }
                _ => DVec3::new(x, y, z + 1.),
            };
            Emitter {
                position: center.position.0 + center.orientation.transform_vector(offset),
                velocity,
                radius,
            }
        };
        self.voices.retain(|&(k, id)| {
            if !mixer.is_playing(id) {
                return false;
            }
            if let Some((_, radius)) = files.get(&k) {
                mixer.update(id, emitter(k, *radius), Playback::default());
            }
            true
        });
        for k in self.pending.drain(..) {
            if let Some((clip, radius)) = files.get(&k) {
                let looping = k == HALT && spec.devices.pass_alarm == PassAlarm::Loop;
                let id = mixer.play(
                    clip.clone(),
                    emitter(k, *radius),
                    Playback::default(),
                    looping,
                );
                self.voices.push((k, id));
            }
        }
    }
}

impl Soundscape {
    pub fn handles(&mut self, driver: Controls, safety: Controls) {
        self.requested = driver;
        self.safety = safety;
    }

    pub(super) fn cab_controls(&mut self, t: &Train) {
        let spec = t.specification();
        if let Some(old) = self.cab.driver.replace(self.requested) {
            self.cab.change(
                old,
                self.requested,
                spec.handles.driver_power,
                spec.brake.system == BrakeSystem::AutomaticAir,
            );
        }
        let c = self.safety;
        let resume = c.direction != Direction::Neutral
            && c.power > 0
            && c.brake == 0
            && !c.emergency
            && !c.hold;
        if resume != self.cab.breaker {
            if resume {
                self.cab.queue((Breaker, "on"));
            }
            self.cab.queue((Breaker, "off"));
            self.cab.breaker = resume;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Result<(tempfile::TempDir, Soundscape)> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("tone.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        fs::write(
            dir.path().join("sound.cfg"),
            "Version 1.0\n[Master Controller]\nUp=tone.wav\nMax=tone.wav\n[Brake Handle]\nApplyFast=tone.wav\nMax=tone.wav\n[Brake]\nEmergency=tone.wav\n[Reverser]\nOff=tone.wav\n[Breaker]\nOn=tone.wav\nOff=tone.wav\n[Pilot Lamp]\nOn=tone.wav\nOff=tone.wav\n[Others]\nHalt=tone.wav\n",
        )?;
        let scene = Soundscape::new(Some(dir.path()))?;
        Ok((dir, scene))
    }

    #[test]
    fn handles_use_driver_input_and_breaker_uses_safety_output() -> Result<()> {
        let (_dir, mut s) = fixture()?;
        let t = Train::new(crate::demo_train()?, 400., 0.)?;
        let route = crate::demo_route()?;
        let ear = route.track.follow(TrackDistance(400.), false)?.position.0;
        let idle = Controls::default();
        let power = Controls { power: 1, ..idle };
        let brake = Controls { brake: 4, ..idle };
        let eb = Controls {
            emergency: true,
            ..brake
        };
        let mut previous = 0;
        for (driver, safety, added) in [
            (idle, idle, 0),
            (power, idle, 1),
            (power, power, 2),
            (power, power, 0),
            (brake, brake, 2),
            (eb, eb, 2),
        ] {
            s.handles(driver, safety);
            s.tick(&t, &route, ear)?;
            assert_eq!(s.mixer.voices(), previous + added);
            previous += added;
        }
        assert!(s.peak > 0.);
        Ok(())
    }

    #[test]
    fn pass_alarm_starts_before_station_halts_at_exit_and_resets_on_jump() -> Result<()> {
        let (dir, mut s) = fixture()?;
        let path = dir.path().join("test.csv");
        let route = openbve_formats::route::parse_route(
            &path,
            "With Track\n0,.Pitch 0\n400,.Sta Test;;;1;L\n450,.Stop 0;5;5\n800,.Pitch 0",
            1,
        )?;
        s.load_announcements(&route, &path)?;
        let mut at = |pos, expected| -> Result<()> {
            let mut dat = crate::demo_train()?;
            dat.devices.pass_alarm = PassAlarm::Loop;
            let t = Train::new(dat, pos, 15.)?;
            let ear = route.track.follow(TrackDistance(pos), false)?.position.0;
            for _ in 0..22 {
                s.tick(&t, &route, ear)?;
            }
            assert_eq!(s.mixer.voices(), expected, "{pos}");
            if pos == 230. {
                s.reset_announcements();
            }
            Ok(())
        };
        for (z, count) in [
            (240., 0),
            (260., 1),
            (470., 1),
            (530., 0),
            (235., 0),
            (260., 0),
            (230., 0),
            (240., 0), // First post-jump sample establishes the new axle positions.
            (260., 1),
        ] {
            at(z, count)?;
        }
        Ok(())
    }

    #[test]
    fn pilot_lamp_changes_only_on_first_open_and_last_close() -> Result<()> {
        let (_dir, mut s) = fixture()?;
        for (open, voices) in [(false, 0), (true, 1), (true, 1), (false, 2)] {
            s.cab.pilot(open);
            assert_eq!(s.cab.pending.len(), voices);
        }
        Ok(())
    }
}
