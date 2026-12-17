//! TrainManager/SafetySystems/DSD/DriverSupervisionDevice.cs and
//! TrainManager/Motor/SteamEngine/CylinderCocks.cs. Only fitted devices
//! participate; these commands are not ATS virtual keys.
use super::{CarIndex, Controls, Direction, STEP, Train};
use openbve_formats::train::{
    BrakeSystem, Intervention, ResetMode, SupervisionConfig, SupervisionTrigger,
};

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum SupervisionState {
    #[default]
    Monitoring,
    Alarm,
    Triggered,
}

#[derive(Debug, Default)]
struct CylinderCocks {
    automatic: bool,
    opened: bool,
    timer: f64,
}
impl CylinderCocks {
    fn toggle(&mut self) {
        self.opened = !self.opened;
        self.timer = 0.;
    }
    fn tick(&mut self, speed: f64) {
        if !self.automatic {
            return;
        }
        if speed == 0. {
            self.timer += STEP;
        }
        // Reference Update uses 5000 elapsed seconds and positive speed.
        if !self.opened && ((speed == 0. && self.timer > 5000.) || speed > 5.) {
            self.toggle();
        }
    }
}

#[derive(Debug)]
struct Device {
    config: SupervisionConfig,
    timer: f64,
    stop_timer: f64,
    state: SupervisionState,
    applying: bool,
    previous: Option<Controls>,
}
impl Device {
    fn reset(&mut self, acknowledge: bool) {
        self.timer = 0.;
        if acknowledge
            && self.state == SupervisionState::Triggered
            && self.stop_timer >= self.config.required_stop
        {
            self.state = SupervisionState::Monitoring;
            self.stop_timer = 0.;
            self.applying = false;
        }
    }
    fn handle(&mut self, power: bool) {
        if matches!(
            (self.config.reset, power),
            (ResetMode::Power, true) | (ResetMode::Brake, false) | (ResetMode::AnyHandle, _)
        ) {
            self.reset(false);
        }
    }
    fn key(&mut self, down: bool) {
        if match self.config.reset {
            ResetMode::Independent => down || self.state != SupervisionState::Triggered,
            ResetMode::HeldKey => down,
            _ => false,
        } {
            self.reset(true);
        }
    }
    fn tick(
        &mut self,
        driver: Controls,
        direction: Direction,
        auto: bool,
        speed: f64,
        perceived: f64,
    ) {
        use SupervisionState::*;
        if auto {
            self.reset(self.state == Triggered && speed == 0.);
        } else if let Some(previous) = self.previous {
            if previous.power != driver.power {
                self.handle(true);
            }
            if previous.brake != driver.brake {
                self.handle(false);
            }
        }
        self.previous = Some(driver);
        self.timer += STEP;
        if self.timer > self.config.alert_time && self.state == Monitoring {
            self.state = Alarm;
        }
        if self.timer > self.config.intervention_time && self.state != Triggered {
            self.state = Triggered;
        }
        self.applying = false;
        if speed == 0.
            && match self.config.trigger {
                SupervisionTrigger::Always => false,
                SupervisionTrigger::TrainMoving => true,
                SupervisionTrigger::DirectionSet => direction == Direction::Neutral,
            }
        {
            self.timer = 0.;
            return;
        }
        if self.state == Triggered {
            self.applying = true;
            if self.config.required_stop != 0. && perceived == 0. {
                self.stop_timer += STEP;
            }
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Equipment {
    device: Option<Device>,
    cocks: Option<CylinderCocks>,
}

impl Train {
    pub fn configure_supervision(&mut self, config: SupervisionConfig) {
        self.auxiliary.device = Some(Device {
            config,
            timer: 0.,
            stop_timer: 0.,
            state: SupervisionState::Monitoring,
            applying: false,
            previous: None,
        });
    }
    pub fn supervision_state(&self) -> SupervisionState {
        self.auxiliary
            .device
            .as_ref()
            .map_or(SupervisionState::Monitoring, |d| d.state)
    }
    pub fn supervision_config(&self) -> Option<SupervisionConfig> {
        self.auxiliary.device.as_ref().map(|d| d.config)
    }
    pub fn driver_supervision(&mut self, pressed: bool) {
        if let Some(d) = &mut self.auxiliary.device {
            d.key(pressed);
        }
    }
    pub fn supervision_handle(&mut self, power: bool) {
        if let Some(d) = &mut self.auxiliary.device {
            d.handle(power);
        }
    }
    /// Plugins/Train.MsTs/Train/VehicleParser.cs only installs these on
    /// steam engines. No equivalent is fitted by the BVE train.dat loader.
    pub fn fit_cylinder_cocks(&mut self, automatic: bool) {
        self.auxiliary.cocks = Some(CylinderCocks {
            automatic,
            ..Default::default()
        });
    }
    pub fn toggle_cylinder_cocks(&mut self) {
        if let Some(c) = &mut self.auxiliary.cocks {
            c.toggle();
        }
    }
    pub fn cylinder_cocks_open(&self, index: CarIndex) -> bool {
        index == self.dat.cab.car && self.auxiliary.cocks.as_ref().is_some_and(|c| c.opened)
    }
    pub fn supervised_controls(&self, mut controls: Controls) -> Controls {
        if let Some(d) = &self.auxiliary.device
            && d.applying
        {
            controls.power = 0;
            if d.config.intervention != Intervention::CutsPower {
                controls.hold = false;
                controls.brake = if self.dat.brake.system == BrakeSystem::AutomaticAir {
                    2
                } else {
                    self.dat.handles.brake
                };
                controls.emergency |= d.config.intervention == Intervention::ApplyEmergencyBrake;
            }
        }
        controls
    }
    pub(super) fn monitor(&mut self, driver: Controls, controls: Controls, auto: bool) -> Controls {
        if let Some(car) = self.cars.get(self.dat.cab.car.0) {
            if let Some(c) = &mut self.auxiliary.cocks {
                c.tick(car.speed);
            }
            if let Some(d) = &mut self.auxiliary.device {
                d.tick(
                    driver,
                    controls.direction,
                    auto,
                    car.speed,
                    car.perceived_speed,
                );
            }
        }
        self.supervised_controls(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openbve_formats::train::parse_train_dat;
    type TestResult = Result<(), Box<dyn std::error::Error>>;
    fn train() -> Result<Train, Box<dyn std::error::Error>> {
        let dat =
            parse_train_dat("OPENBVE 18230\n#ACCELERATION\n0.9,0.9,36,72,2\n#HANDLE\n0\n1\n4\n")?;
        Ok(Train::new(dat, 0., 0.)?)
    }
    fn config() -> SupervisionConfig {
        SupervisionConfig {
            intervention: Intervention::ApplyEmergencyBrake,
            reset: ResetMode::Independent,
            trigger: SupervisionTrigger::Always,
            alert_time: STEP,
            intervention_time: 2. * STEP,
            required_stop: 2. * STEP,
            loop_alert: false,
            loop_alarm: true,
        }
    }
    #[test]
    fn dsd_alarm_intervention_stopped_reset_and_release() -> TestResult {
        let mut t = train()?;
        t.configure_supervision(config());
        let c = Controls {
            power: 1,
            ..Default::default()
        };
        assert_eq!(t.monitor(c, c, false), c);
        assert_eq!(t.supervision_state(), SupervisionState::Monitoring);
        t.monitor(c, c, false);
        assert_eq!(t.supervision_state(), SupervisionState::Alarm);
        let forced = t.monitor(c, c, false);
        assert!(!t.supervised_controls(Controls { hold: true, ..c }).hold);
        assert_eq!((forced.power, forced.brake, forced.emergency), (0, 4, true));
        t.driver_supervision(true);
        assert_eq!(t.supervision_state(), SupervisionState::Triggered);
        t.monitor(c, c, false);
        t.driver_supervision(false);
        assert_eq!(t.supervision_state(), SupervisionState::Triggered);
        t.driver_supervision(true);
        assert_eq!(t.supervision_state(), SupervisionState::Monitoring);
        assert_eq!(t.supervised_controls(c), c);
        Ok(())
    }
    #[test]
    fn dsd_direction_and_handle_modes_ai_and_plugin_brakes() -> TestResult {
        let mut t = train()?;
        let c = Controls {
            power: 1,
            direction: Direction::Neutral,
            ..Default::default()
        };
        t.configure_supervision(SupervisionConfig {
            reset: ResetMode::Power,
            trigger: SupervisionTrigger::DirectionSet,
            intervention: Intervention::CutsPower,
            ..config()
        });
        for _ in 0..10 {
            assert_eq!(t.monitor(c, c, false), c);
        }
        let active = Controls {
            direction: Direction::Forward,
            ..c
        };
        for _ in 0..10 {
            assert_eq!(t.monitor(active, active, true), active);
        }
        for _ in 0..10 {
            t.supervision_handle(true);
            assert_eq!(t.monitor(active, active, false), active);
        }
        let plugin = Controls {
            brake: 2,
            emergency: true,
            ..active
        };
        t.monitor(active, plugin, false);
        assert_eq!(
            t.monitor(active, plugin, false),
            Controls { power: 0, ..plugin }
        );
        Ok(())
    }
    #[test]
    fn cylinder_toggle_requires_fitted_engine_and_respects_automatic_threshold() -> TestResult {
        let mut t = train()?;
        let driver = t.dat.cab.car;
        t.toggle_cylinder_cocks();
        assert!(!t.cylinder_cocks_open(driver));
        t.fit_cylinder_cocks(false);
        t.toggle_cylinder_cocks();
        assert!(t.cylinder_cocks_open(driver));
        assert!(!t.cylinder_cocks_open(CarIndex(driver.0 + 1)));
        t.toggle_cylinder_cocks();
        assert!(!t.cylinder_cocks_open(driver));
        let mut c = CylinderCocks {
            automatic: true,
            ..Default::default()
        };
        c.tick(5.);
        assert!(!c.opened);
        c.tick(5.01);
        assert!(c.opened);
        Ok(())
    }
}
