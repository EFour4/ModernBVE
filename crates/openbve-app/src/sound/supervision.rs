//! Alert, intervention alarm and acknowledgement sounds belong to the
//! driver's car and follow its pose rather than the camera.
use super::*;
use openbve_sim::SupervisionState;

struct Cue {
    clip: Clip,
    position: DVec3,
    radius: f64,
}
#[derive(Default)]
pub(super) struct Alerts {
    clips: [Option<Cue>; 3],
    voice: Option<VoiceId>,
    previous: SupervisionState,
}
impl Alerts {
    pub(super) fn load(
        &mut self,
        files: &AssetVfs,
        warnings: &mut Vec<String>,
        mut decode: impl FnMut(&str, bool) -> Result<Option<Clip>>,
    ) {
        match openbve_formats::cab::read_supervision_sounds(files) {
            Ok(cues) => {
                for (cue, slot) in cues.into_iter().zip(&mut self.clips) {
                    let Some(cue) = cue else {
                        continue;
                    };
                    match decode(&cue.name, true) {
                        Ok(Some(clip)) => {
                            *slot = Some(Cue {
                                clip,
                                position: cue.position,
                                radius: cue.radius,
                            })
                        }
                        Ok(None) => {}
                        Err(e) => warnings.push(format!("DSD {}: {e:#}", cue.name)),
                    }
                }
            }
            Err(e) => warnings.push(format!("DSD sound.xml: {e}")),
        }
    }
    pub(super) fn tick(
        &mut self,
        mixer: &mut Mixer,
        t: &Train,
        car: &TrackFollower,
        velocity: DVec3,
    ) {
        let state = t.supervision_state();
        let changed = state != self.previous;
        if changed {
            if let Some(id) = self.voice.take() {
                mixer.stop(id);
            }
            self.previous = state;
        }
        if !changed && self.voice.is_none() {
            return;
        }
        let Some(cfg) = t.supervision_config() else {
            return;
        };
        let (index, looping) = match state {
            SupervisionState::Alarm => (0, cfg.loop_alert),
            SupervisionState::Triggered => (1, cfg.loop_alarm),
            SupervisionState::Monitoring => (2, false),
        };
        let Some(cue) = &self.clips[index] else {
            return;
        };
        let o = car.orientation;
        let p = cue.position;
        let emitter = Emitter {
            position: car.position.0 + o.side * p.x + o.up * p.y + o.direction * p.z,
            velocity,
            radius: cue.radius,
        };
        if changed {
            self.voice = Some(mixer.play(cue.clip.clone(), emitter, Playback::default(), looping));
        } else if let Some(id) = self.voice {
            if mixer.is_playing(id) {
                mixer.update(id, emitter, Playback::default());
            } else {
                self.voice = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbve_formats::train::{
        Intervention, ResetMode, SupervisionConfig, SupervisionTrigger, parse_train_dat,
    };
    #[test]
    fn sound_xml_alert_alarm_and_reset_replace_one_another() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("tone.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        fs::write(
            dir.path().join("sound.xml"),
            "<openBVE><CarSounds><DriverSupervisionDevice><Alert><FileName>tone.wav</FileName><Position>1,2,3</Position><Radius>7</Radius></Alert><Alarm><FileName>tone.wav</FileName></Alarm><Reset><FileName>tone.wav</FileName></Reset></DriverSupervisionDevice></CarSounds></openBVE>",
        )?;
        let mut scene = Soundscape::new(Some(dir.path()))?;
        let alert = scene.supervision.clips[0]
            .as_ref()
            .context("missing alert")?;
        assert_eq!((alert.radius, alert.position), (7., DVec3::new(1., 2., 3.)));
        assert_eq!(
            scene.supervision.clips[1].as_ref().map(|a| a.radius),
            Some(5.)
        );
        let mut train = Train::new(
            parse_train_dat("OPENBVE 18230\n#ACCELERATION\n0.9,0.9,36,72,2\n#HANDLE\n0\n1\n4\n")?,
            100.,
            0.,
        )?;
        train.configure_supervision(SupervisionConfig {
            intervention: Intervention::ApplyBrake,
            reset: ResetMode::Independent,
            trigger: SupervisionTrigger::Always,
            alert_time: STEP / 2.,
            intervention_time: 2. * STEP,
            required_stop: 0.,
            loop_alert: true,
            loop_alarm: true,
        });
        let route = openbve_formats::route::parse_route(
            Path::new("test.csv"),
            "With Track\n0,.Pitch 0\n200,.Pitch 0",
            1,
        )?;
        let ear = DVec3::Z * 100.;
        scene.tick(&train, &route, ear)?;
        assert_eq!(scene.mixer.voices(), 0);
        let mut ids = vec![];
        for _ in 0..3 {
            train.step(Default::default(), Default::default());
            scene.tick(&train, &route, ear)?;
            assert_eq!(scene.mixer.voices(), 1);
            ids.push(scene.supervision.voice);
        }
        assert_eq!(ids[0], ids[1]);
        assert_ne!(ids[1], ids[2]);
        train.driver_supervision(true);
        scene.tick(&train, &route, ear)?;
        assert_ne!(scene.supervision.voice, ids[2]);
        assert_eq!(scene.mixer.voices(), 1);
        let reset = &scene.supervision.clips[2]
            .as_ref()
            .context("missing reset cue")?
            .clip;
        let ticks = (reset.samples().len() * HZ as usize).div_ceil(reset.rate() as usize);
        for _ in 0..=ticks {
            scene.tick(&train, &route, ear)?;
        }
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }
}
