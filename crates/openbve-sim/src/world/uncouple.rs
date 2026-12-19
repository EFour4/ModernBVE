//! ProcessControls.Digital.cs:711-789 and CarBase.Uncouple. Keep the
//! selected car and move the other group into an independent train.
use super::*;
use openbve_formats::train::UncouplingBehaviour;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CouplerEnd {
    Front,
    Rear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UncoupleError {
    #[error("no adjacent car at this end")]
    EndOfTrain,
    #[error("this coupler cannot be released")]
    Fixed,
}

impl World<'_> {
    pub fn driver(&self, id: TrainId) -> Option<Driver> {
        self.traffic.get(id.0).map(|t| t.driver)
    }

    /// Detached cars still occupy track and can be seen from the cab.
    pub fn detached(&self, id: TrainId) -> impl Iterator<Item = (&Train, Controls)> {
        self.traffic.iter().filter_map(move |t| match t.driver {
            Driver::Manual(c) if t.detached_from == Some(id) => Some((&t.train, c)),
            _ => None,
        })
    }

    /// The player keeps the same TrainId. Return its new camera car.
    pub fn uncouple(
        &mut self,
        id: TrainId,
        car: CarIndex,
        end: CouplerEnd,
    ) -> Result<CarIndex, UncoupleError> {
        use UncouplingBehaviour::*;
        let player = self
            .traffic
            .get_mut(id.0)
            .filter(|t| t.detached_from.is_none())
            .ok_or(UncoupleError::EndOfTrain)?;
        let train = &mut player.train;
        let cut = car.0.saturating_add(usize::from(end == CouplerEnd::Rear));
        if cut == 0 || cut >= train.cars.len() {
            return Err(UncoupleError::EndOfTrain);
        }
        // Front of car N is the coupler owned by car N-1.
        let coupler = &train.cars[cut - 1].spec.coupler;
        if !coupler.can_uncouple {
            return Err(UncoupleError::Fixed);
        }
        // CarBase.cs:461-462,493-494 uses the last retained car for
        // brake policy and release sound, even after a front cut.
        let retained_tail = match end {
            CouplerEnd::Front => train.cars.len() - 1,
            CouplerEnd::Rear => cut - 1,
        };
        let behaviour = train.cars[retained_tail].spec.coupler.behaviour;
        let mut detached = train.cars.split_off(cut);
        let mut first = 0;
        if end == CouplerEnd::Front {
            first = cut;
            std::mem::swap(&mut train.cars, &mut detached);
        }
        let old_driver = train.dat.cab.car.0;
        let mut other = Train {
            auxiliary: Default::default(),
            dat: train.dat.clone(),
            cars: detached,
            has_driver_cab: false,
            reverse_route: train.reverse_route,
            length: 0.,
            front: train.front,
            speed: train.speed,
            acceleration: train.acceleration,
            driver_body: train.driver_body.clone(),
            loading_sway: None,
            constant_speed: false,
            step_count: train.step_count,
            power: Default::default(),
            doors: train.doors.clone(),
            station: StationState::Approaching,
            boarding_departure: 0.,
            next_station: train.next_station,
            station_rng: train.station_rng.clone(),
            request: None,
            request_result: None,
            slow_pass: None,
        };
        train.rebase(old_driver.checked_sub(first));
        other.rebase(None);
        // Changing the leading car is not a reverse beacon crossing.
        player.receiver = receiver_position(train);
        player.sync_elapsed = 0.;
        let mut static_controls = Controls {
            direction: Direction::Neutral,
            ..Default::default()
        };
        if let Driver::Manual(c) = &mut player.driver {
            if behaviour == EmergencyPlayer {
                static_controls.brake = c.brake;
                static_controls.emergency = c.emergency;
            }
            if matches!(behaviour, Emergency | EmergencyPlayer) {
                c.power = 0;
                c.emergency = true;
                c.hold = false;
            } else if behaviour == Released {
                c.brake = 0;
                c.emergency = false;
                c.hold = false;
            }
        }
        if matches!(behaviour, Emergency | EmergencyUncoupledConsist) {
            static_controls.emergency = true;
        }
        let destination = player.destination;
        self.traffic.push(Traffic {
            detached_from: Some(id),
            receiver: receiver_position(&other),
            destination,
            sync_elapsed: 0.,
            train: other,
            driver: Driver::Manual(static_controls),
            score: SessionScore::new(&[], None),
        });
        self.refresh();
        Ok(CarIndex(car.0 - first))
    }
}

impl Train {
    pub fn has_driver_cab(&self) -> bool {
        self.has_driver_cab
    }

    fn rebase(&mut self, driver: Option<usize>) {
        // Preserve the individual cars, pressures, speeds, calibrated
        // motor curves and previous poses. Shift jump offsets only.
        let origin = self
            .cars
            .first()
            .map_or(0., |c| c.offset - 0.5 * c.spec.length);
        for car in &mut self.cars {
            car.offset -= origin;
        }
        self.sync_ends();
        self.speed = self.cars.iter().map(|car| car.speed).sum::<f64>() / self.cars.len() as f64;
        if let Some(i) = driver.filter(|&i| i < self.cars.len()) {
            self.dat.cab.car = CarIndex(i);
        } else {
            // A train.dat consist has one authored interior. When it was
            // removed, CarBase falls back to a forward seat on car zero.
            self.has_driver_cab = false;
            self.dat.cab.car = CarIndex(0);
            self.dat.cab.position.x = 0.;
            self.dat.cab.position.y = 2.;
            self.dat.cab.position.z = self.cars.first().map_or(0., |c| 0.5 * c.spec.length);
        }
    }
}
