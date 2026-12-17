//! Pressure transfers in TrainManager/Brake/AirBrake. The half steps are
//! intentional: source and destination move towards their shared pressure.

use super::{Brake, BrakeControl, BrakeSystem};

const TOLERANCE: f64 = 5_000.;
const AUX_PIPE_COEFFICIENT: f64 = 0.5;

/// CarBrake.GetRate, including residual flow as the pressure gap approaches zero.
fn rate(ratio: f64, factor: f64) -> f64 {
    let remaining = 1. - ratio.clamp(0., 1.);
    1.5 * factor * (1.01 - remaining * remaining)
}

fn valve(gap: f64) -> f64 {
    ((gap - TOLERANCE) / TOLERANCE).min(1.)
}

/// Scale a transfer at both ends if the second pressure change would
/// exceed capacity. The ratio depends on the two vessel volumes.
fn transfer(first: &mut f64, second: &mut f64, limit: f64) {
    if *second > limit {
        *first *= limit / *second;
        *second = limit;
    }
}

impl Brake {
    pub(super) fn pneumatics(
        &mut self,
        dt: f64,
        notch: u32,
        fraction: f64,
        emergency: bool,
        blend: bool,
    ) {
        if self.main_equipment {
            if self.compressor {
                if self.p.main > self.limits.reservoir_max {
                    self.compressor = false;
                } else {
                    self.p.main += 5_000. * dt;
                }
            } else if self.p.main < self.limits.reservoir_min {
                self.compressor = true;
            }
            if emergency {
                self.vent(dt, 250_000.);
            }
        }
        let demand = fraction * self.limits.service;
        match self.system {
            BrakeSystem::AutomaticAir => {
                match notch {
                    0 => self.recharge(dt),
                    2 => self.vent(dt, 50_000.),
                    _ => {}
                }
                self.pipe(dt, emergency);
                self.automatic(dt);
            }
            BrakeSystem::StraightAir => {
                self.recharge(dt);
                self.pipe(dt, emergency);
                self.refill_auxiliary(dt, 1., 400_000.);
                // A loss of pipe pressure also trips straight air.
                let tripped = emergency || self.p.pipe + TOLERANCE < self.p.auxiliary;
                let target = self.target(demand, tripped, blend);
                self.straight(dt, target, tripped);
                self.indicator(dt, demand, emergency);
            }
            BrakeSystem::ElectricCommand => {
                let target = self.target(demand, emergency, blend);
                self.electric(dt, target, emergency);
                self.p.straight = if emergency {
                    self.limits.emergency
                } else {
                    demand
                };
            }
        }
    }

    fn vent(&mut self, dt: f64, speed: f64) {
        let ratio = self.p.equalizing / (1.005 * self.limits.operating());
        self.p.equalizing -= rate(ratio, speed * dt).min(self.p.equalizing);
    }

    fn recharge(&mut self, dt: f64) {
        let normal = 1.005 * self.limits.operating();
        let gap = normal - self.p.equalizing;
        let r = rate(gap / normal, 200_000. * dt)
            .min(gap)
            .min(self.p.main - self.p.equalizing);
        // The reference applies dt a second time on the reservoir side.
        self.p.equalizing += self.draw_main(r, r * 0.01 * dt);
    }

    fn draw_main(&mut self, mut r: f64, mut debit: f64) -> f64 {
        transfer(&mut r, &mut debit, self.p.main);
        self.p.main -= 0.5 * debit;
        0.5 * r
    }

    fn pipe(&mut self, dt: f64, emergency: bool) {
        if !self.main_equipment {
            return;
        }
        let gap = self.p.equalizing - self.p.pipe;
        let flow = 0.5 + 1.5 * gap.abs() / (1.005 * self.limits.operating());
        if gap < -TOLERANCE {
            let speed = if emergency { 5_000_000. } else { 1_500_000. };
            self.p.pipe -= (flow * speed * dt).min(-gap);
        } else if gap > TOLERANCE {
            let r = (flow * 10_000_000. * dt)
                .min(gap)
                .min(self.limits.operating() - self.p.pipe);
            self.p.pipe += self.draw_main(r, r * self.pipe_coefficient);
        }
    }

    fn refill_auxiliary(&mut self, dt: f64, opening: f64, speed: f64) {
        let gap = self.p.pipe - self.p.auxiliary;
        if gap > TOLERANCE {
            let max = 0.975 * self.limits.operating();
            let room = max - self.p.auxiliary;
            let mut r = rate(gap * opening / max, speed * dt).min(gap).min(room);
            let mut debit = r / AUX_PIPE_COEFFICIENT;
            transfer(&mut r, &mut debit, room.min(self.p.pipe));
            self.p.auxiliary += 0.5 * r;
            self.p.pipe -= 0.5 * debit;
        }
    }

    fn automatic(&mut self, dt: f64) {
        let gap = self.p.auxiliary - self.p.pipe;
        if gap > TOLERANCE {
            let cylinder_gap = self.p.auxiliary - self.p.cylinder;
            let max = 0.975 * self.limits.operating();
            if cylinder_gap.abs() > TOLERANCE {
                let ratio = cylinder_gap.abs() * valve(cylinder_gap.abs()) / max;
                let flow = rate(
                    ratio,
                    self.cylinder_rate.up * self.cylinder_coefficient * dt,
                );
                if cylinder_gap > 0. {
                    self.fill_cylinder(flow);
                } else {
                    let mut r = flow.min(max - self.p.auxiliary).min(-cylinder_gap);
                    let mut debit = r / self.cylinder_coefficient;
                    transfer(&mut r, &mut debit, -cylinder_gap);
                    self.p.auxiliary += 0.5 * r;
                    self.p.cylinder -= 0.5 * debit;
                }
            }
        } else if gap < -TOLERANCE {
            let opening = valve(-gap);
            self.refill_auxiliary(dt, opening, 200_000.);
            self.exhaust(dt, self.p.cylinder, opening);
        }
    }

    fn fill_cylinder(&mut self, flow: f64) {
        let gap = self.p.auxiliary - self.p.cylinder;
        let mut debit = flow.min(gap);
        let mut r = debit / self.cylinder_coefficient;
        transfer(
            &mut debit,
            &mut r,
            gap.min(self.limits.emergency - self.p.cylinder),
        );
        self.p.auxiliary -= 0.5 * debit;
        self.p.cylinder += 0.5 * r;
    }

    fn exhaust(&mut self, dt: f64, gap: f64, opening: f64) {
        let ratio = gap * opening / self.limits.emergency;
        self.p.cylinder -= rate(ratio, self.cylinder_rate.down * dt).min(gap);
    }

    fn target(&self, demand: f64, emergency: bool, blend: bool) -> f64 {
        let target = if emergency {
            self.limits.emergency
        } else {
            demand
        };
        if !blend {
            return target;
        }
        match self.control {
            BrakeControl::None => target,
            BrakeControl::ClosingValve => 0.,
            BrakeControl::DelayFilling => {
                // BVE subtracts full rated motor deceleration here, even
                // while the actual motor is still waiting on its delay.
                let deficit =
                    target / self.limits.service * self.service_deceleration - self.regen.maximum;
                if deficit > 0. {
                    (deficit / self.service_deceleration).min(1.) * self.limits.service
                } else {
                    0.
                }
            }
        }
    }

    fn charge_rate(&self, emergency: bool) -> f64 {
        if emergency {
            self.cylinder_rate.up
        } else {
            0.3 * self.cylinder_rate.up
        }
    }

    fn straight(&mut self, dt: f64, target: f64, emergency: bool) {
        if self.p.cylinder > target + TOLERANCE || target == 0. {
            self.exhaust(dt, self.p.cylinder - target, 1.);
        } else if self.p.cylinder + TOLERANCE < target {
            let ratio = (self.p.auxiliary - self.p.cylinder) / self.limits.emergency;
            let speed = 2. * self.charge_rate(emergency) * self.cylinder_coefficient;
            self.fill_cylinder(rate(ratio, speed * dt));
        }
    }

    fn indicator(&mut self, dt: f64, demand: f64, emergency: bool) {
        let gap = if emergency { 0. } else { demand } - self.p.straight;
        if gap.abs() > TOLERANCE {
            let speed = if emergency {
                400_000.
            } else if gap < 0. {
                200_000.
            } else {
                300_000.
            };
            self.p.straight +=
                gap.signum() * rate(gap.abs() / self.limits.emergency, speed * dt).min(gap.abs());
        }
    }

    fn electric(&mut self, dt: f64, target: f64, emergency: bool) {
        if self.p.cylinder > target + TOLERANCE || target == 0. {
            // Electric command samples the entire pressure during exhaust,
            // whereas straight air samples only excess above the target.
            self.exhaust(dt, self.p.cylinder, 1.);
        } else if (self.p.cylinder + TOLERANCE < target || target == self.limits.emergency)
            && self.p.cylinder + TOLERANCE < self.p.main
        {
            let gap = target.min(self.p.main) - self.p.cylinder;
            let r = rate(
                gap / self.limits.emergency,
                2. * self.charge_rate(emergency) * dt,
            )
            .min(gap);
            let coefficient =
                self.cylinder_coefficient * self.pipe_coefficient / AUX_PIPE_COEFFICIENT;
            self.p.cylinder += self.draw_main(r, r * coefficient);
        }
    }
}
