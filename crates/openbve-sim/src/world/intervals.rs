//! Loading.cs assigns a timetable delta to each SimpleHumanDriverAI.
//! Reconstruct from the last scheduled station when seeking in route time.
use super::*;
pub(super) struct Service {
    pub id: TrainId,
    pub train: Train,
    pub controls: Controls,
    pub active: bool,
    clock: f64,
    delta: f64,
    switches: Vec<TrackSwitch>,
}
impl Service {
    pub fn spawn(r: &Route, player: &Train, now: f64, switches: &[TrackSwitch]) -> Vec<Self> {
        r.settings
            .intervals
            .iter()
            .enumerate()
            .filter_map(|(index, &delta)| {
                let mut train = Train::with_consist(
                    player.dat.clone(),
                    Consist {
                        plugin: None,
                        driver_view: Default::default(),
                        cars: player.cars.iter().map(|c| c.spec.clone()).collect(),
                        warnings: vec![],
                    },
                    0.,
                    0.,
                )
                .ok()?;
                let mut stops = r.stations.iter().enumerate().filter_map(|(i, s)| {
                    let x = train.station_stop(s)?.position;
                    let arrival = s.arrival.or_else(|| s.departure.map(|t| t - s.dwell))?;
                    Some((i, s, x, arrival))
                });
                let first = stops.next()?;
                let (i, station, position, clock) = stops
                    .take_while(|p| p.3 <= now + delta)
                    .last()
                    .unwrap_or(first);
                train.jump_to(i, station, position);
                switches::initialize(&mut train, r, switches);
                let mut service = Self {
                    id: TrainId(usize::MAX - index),
                    train,
                    controls: Default::default(),
                    active: false,
                    clock,
                    delta,
                    switches: switches.to_vec(),
                };
                if let Err(e) = service.advance(r, now, switches, &[], &[]) {
                    eprintln!("RunInterval {delta} at {now}: {e}");
                    return None;
                }
                Some(service)
            })
            .collect()
    }

    pub fn advance(
        &mut self,
        r: &Route,
        now: f64,
        switches: &[TrackSwitch],
        signals: &[Signal],
        others: &[Traffic],
    ) -> Result<(), SimError> {
        let until = now + self.delta;
        self.active = self.clock <= until + STEP * 0.5;
        // Don't fast-forward unbounded intervals supplied by a malformed route.
        if !until.is_finite() || until - self.clock > 43200. {
            self.active = false;
            return Ok(());
        }
        while until - self.clock >= STEP * 0.5 {
            self.controls = self.train.drive(self.id, r, signals, others, switches);
            update_axles(&mut self.train, r, &mut self.switches, 0., &[])?;
            self.train.move_cars();
            self.train.service(&r.stations, self.clock, true);
            self.train.integrate(self.controls, self.clock);
            self.clock += STEP;
        }
        Ok(())
    }
}
