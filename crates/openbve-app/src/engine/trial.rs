//! Opt-in desktop endurance run, using the same manual inputs as tests/legacy.rs.
//! Traction and braking remain under the actual train plugin throughout.
use super::*;
use crate::safety::replay::{self, Command};

#[derive(Default)]
pub(super) struct Run {
    cruise: f64,
    stopped: u64,
    last: usize,
    retry: Option<u64>,
    finished: bool,
    moving: bool,
    initial_beacons: u64,
    pub(super) factor: f64,
}

impl Engine<'_> {
    pub fn start_trial(&mut self) -> Result<()> {
        let Ok(value) = std::env::var("MODERNBVE_TML_TRIAL") else {
            return Ok(());
        };
        let cruise = value
            .parse::<f64>()
            .context("expected TML trial time multiplier")?;
        anyhow::ensure!(
            (1.0..=32.0).contains(&cruise)
                && self.plugin.is_some()
                && self.route.stations.len() == 27
                && self.route.stations[0].name.trim() == "TUM",
            "TML trial requires TMLDN, active ATS and a multiplier of 1 to 32"
        );
        self.trial = Some(Run {
            cruise,
            initial_beacons: self.beacons,
            ..Run::default()
        });
        Ok(())
    }

    pub fn trial_finished(&self) -> bool {
        self.trial.as_ref().is_some_and(|run| run.finished)
    }

    pub fn trial_rate(&self) -> Option<f64> {
        self.trial.as_ref().map(|run| run.factor)
    }
}

impl Run {
    pub(super) fn rate(&self, train: &Train) -> f64 {
        if train.speed().abs() < 0.01 && matches!(train.station(), StationState::Boarding { .. }) {
            32.
        } else if self.moving && train.position() < 2550. {
            // Play the opening departure and first track announcement at real time.
            1.
        } else {
            self.cruise
        }
    }

    pub(super) fn drive(&mut self, engine: &mut Engine<'_>) -> Result<()> {
        let i = engine.world.ticks();
        let hz = u64::from(HZ);
        anyhow::ensure!(
            i < hz * 5600 && engine.plugin.is_some(),
            "TML run timed out or ATS detached"
        );
        if i <= replay::launch(true) + 15 {
            for command in replay::actions(true, i) {
                match command {
                    Command::Close => engine
                        .world
                        .train_mut(engine.id)
                        .context("train")?
                        .doors
                        .close(Side::Both),
                    Command::Controls(c) => engine.controls = c,
                    Command::Key(k, down) => engine.input(Action::Key(k, down))?,
                }
            }
        }
        if let Some(at) = self.retry {
            match i.saturating_sub(at) {
                0 => engine.controls.brake = 7,
                15 => engine.controls.brake = 8,
                30 => engine.input(Action::Key(0, true))?,
                45 => {
                    engine.input(Action::Key(0, false))?;
                    self.retry = None;
                }
                _ => {}
            }
        }
        let t = engine.train()?;
        self.moving |= t.speed() > 1.;
        if !self.moving || t.speed().abs() >= 0.01 {
            self.stopped = 0;
            return Ok(());
        }
        self.stopped += 1;
        if !self.stopped.is_multiple_of(hz) {
            return Ok(());
        }
        if let StationState::Boarding { station, departure } = t.station() {
            let stops = engine.world.score(engine.id).context("score")?.stops.len();
            if self.last != station || self.stopped == hz {
                eprintln!(
                    "TML {} stops={stops} m={:.2} beacons={} tick={i}",
                    engine.route.stations[station].name,
                    t.position(),
                    engine.beacons - self.initial_beacons
                );
            }
            self.last = station;
            if station + 1 == engine.route.stations.len() {
                anyhow::ensure!(
                    stops == engine.route.stations.len(),
                    "missed station, {stops} recorded"
                );
                self.finished = true;
            } else if engine.world.time() >= departure {
                engine
                    .world
                    .train_mut(engine.id)
                    .context("train")?
                    .doors
                    .close(Side::Both);
            }
        } else if let Some((idx, s)) = engine
            .route
            .stations
            .iter()
            .enumerate()
            .skip(self.last + 1)
            .find(|(_, s)| {
                t.station_stop(s).is_some_and(|m| {
                    let d = m.position.0 - t.position();
                    d < m.backward && d > -m.forward
                })
            })
        {
            self.last = idx;
            engine
                .world
                .train_mut(engine.id)
                .context("train")?
                .open_doors(s.doors);
        } else if self.stopped >= hz * 180 {
            anyhow::bail!("TML stalled at {} m", t.position());
        } else if t.doors.secured() && self.stopped.is_multiple_of(5 * hz) {
            self.retry = Some(i + 1);
        }
        Ok(())
    }
}
