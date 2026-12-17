//! TrainManager/Car/Windscreen and Panel2CfgParser.CreateElement.
//! Drop positions are fixed at panel load. Visibility is driven by simulation time.
use super::Windscreen;
use crate::script::ScriptRandom;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precipitation {
    Rain,
    Snow,
}

#[derive(Clone, Debug)]
pub struct DropSlot {
    pub position: [f64; 2],
    pub texture: usize,
    pub visible: Option<Precipitation>,
    remaining: f64,
}

pub struct Glass {
    slots: Vec<DropSlot>,
    random: ScriptRandom,
    position: u8,
    increasing: bool,
    travel: f64,
    hold: f64,
    timer_ms: f64,
}
impl Glass {
    pub fn new(config: &Windscreen, variants: usize, seed: i32) -> Self {
        let mut random = ScriptRandom::seeded(seed);
        let [x, y] = config.top_left;
        let [right, bottom] = config.bottom_right;
        let slots = (0..config.drops)
            .map(|i| DropSlot {
                texture: random.draw(0., variants as f64, true) as usize,
                position: [
                    x + (right - x) * f64::from(i) / f64::from(config.drops),
                    y + (bottom - y) * random.draw(0., 1., false),
                ],
                visible: None,
                remaining: 0.,
            })
            .collect();
        Self {
            slots,
            random,
            position: endpoint(config.rest_right),
            increasing: config.rest_right,
            travel: 0.,
            hold: 0.,
            timer_ms: 0.,
        }
    }
    pub fn slots(&self) -> &[DropSlot] {
        &self.slots
    }
    pub fn position(&self) -> u8 {
        self.position
    }

    pub fn update(&mut self, config: &Windscreen, dt: f64, speed: u8, [rain, snow]: [i32; 2]) {
        if !dt.is_finite() || dt <= 0. {
            return;
        }
        self.sweep(config, dt, speed);
        let intensity = rain.max(snow).clamp(0, 100);
        if intensity > 0 && !self.slots.is_empty() {
            self.timer_ms += dt * 1000.;
            let available = |s: &&DropSlot| s.visible.is_none() && s.remaining <= 0.;
            let count = self.slots.iter().filter(available).count();
            let index = if count > 0 {
                self.random.draw(0., count as f64, true) as usize
            } else {
                0
            };
            let dev = f64::from(800 / intensity);
            let interval = f64::from(2000 / intensity) + self.random.draw(dev, dev * 2., true);
            if self.timer_ms > interval {
                self.timer_ms = 0.;
                if let Some(slot) = self
                    .slots
                    .iter_mut()
                    .filter(|s| s.visible.is_none() && s.remaining <= 0.)
                    .nth(index)
                {
                    let flake = self.random.draw(0., 100., true) < f64::from(snow) || rain == 0;
                    slot.visible = Some(if flake {
                        Precipitation::Snow
                    } else {
                        Precipitation::Rain
                    });
                    slot.remaining = self.random.draw(0., config.drop_life, false);
                }
            }
        }
        for slot in &mut self.slots {
            slot.remaining -= dt;
            if slot.remaining <= 0. && slot.visible.take().is_some() {
                slot.remaining = self.random.draw(0., 0.5 * config.drop_life, false);
            }
        }
    }

    fn sweep(&mut self, config: &Windscreen, dt: f64, speed: u8) {
        let rest = endpoint(config.rest_right);
        if speed == 0 && self.position == rest {
            self.travel = 0.;
            self.hold = 0.;
            return;
        }
        if speed == 1 && self.position == endpoint(config.hold_right) {
            self.hold += dt;
            if self.hold <= config.hold_time {
                return;
            }
        }
        self.travel += dt;
        if self.travel <= config.wipe_speed / 100. {
            return;
        }
        // Wiper.cs moves at most one position unit per update. Index zero
        // is the leftmost drop, corresponding to CurrentPosition = 100.
        self.travel = 0.;
        self.hold = 0.;
        if self.position == 100 {
            self.increasing = false;
        }
        if self.position == 0 {
            self.increasing = true;
        }
        let previous = self.position;
        self.position = if self.increasing {
            self.position + 1
        } else {
            self.position - 1
        };
        let count = self.slots.len();
        if count > 0 {
            let index = |p| count - 1 - (usize::from(p) * count / 100).min(count - 1);
            let i = index(self.position);
            // A dense windscreen can have several slots per position unit.
            // Clear every slot crossed between the two sampled positions.
            let j = if count > 100 { index(previous) } else { i };
            for slot in &mut self.slots[i.min(j)..=i.max(j)] {
                if slot.visible.take().is_some() {
                    slot.remaining = self.random.draw(0., 0.5 * config.drop_life, false);
                }
            }
        }
    }
}

fn endpoint(right: bool) -> u8 {
    if right { 0 } else { 100 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cab::parse_panel2;

    #[test]
    fn wipe_covers_dense_glass_and_parks_on_either_side() {
        for side in ["left", "right"] {
            let panel = parse_panel2(&format!(
                "[Windscreen]\nNumberOfDrops=257\nRestPosition={side}"
            ));
            let cfg = &panel.windscreens[0];
            let mut glass = Glass::new(cfg, 1, 17);
            let parked = glass.position();
            for slot in &mut glass.slots {
                slot.visible = Some(Precipitation::Rain);
                slot.remaining = 99.;
            }
            for _ in 0..100 {
                glass.update(cfg, 0.02, 2, [0; 2]);
            }
            assert!(glass.slots().iter().all(|s| s.visible.is_none()));
            assert_eq!(glass.position(), 100 - parked);
            for _ in 0..110 {
                glass.update(cfg, 0.02, 0, [0; 2]);
            }
            assert_eq!(glass.position(), parked);
        }
    }

    #[test]
    fn weather_slots_timers_and_wipe_follow_panel2() {
        let panel = parse_panel2(
            "[Windscreen]\nTopLeft=10,90\nBottomRight=170,140\nNumberOfDrops=16\nDropSize=12\nDropLife=99\nWipeSpeed=0.5\nRestPosition=Right\nHoldPosition=Left\nHoldTime=0.25\nLayer=5\nDaytimeDrops=one.png,two.png\nNighttimeFlakes=snow.png",
        );
        assert!(panel.warnings.is_empty(), "{:?}", panel.warnings);
        let cfg = &panel.windscreens[0];
        assert_eq!(cfg.day_drops, ["one.png", "two.png"]);
        assert_eq!(cfg.night_flakes, ["snow.png"]);
        assert_eq!((cfg.drop_size, cfg.layer), (12, 5));
        assert_eq!(cfg.hold_time, 0.25);
        let mut glass = Glass::new(cfg, 2, 17);
        assert_eq!(glass.position(), 0);
        for (index, slot) in glass.slots().iter().enumerate() {
            assert_eq!(slot.position[0], 10. + 10. * index as f64);
            assert!((90.0..140.0).contains(&slot.position[1]));
        }
        for _ in 0..150 {
            glass.update(cfg, 0.01, 0, [0, 100]);
        }
        assert!(
            glass
                .slots()
                .iter()
                .all(|s| s.visible == Some(Precipitation::Snow))
        );
        for _ in 0..100 {
            glass.update(cfg, 0.01, 1, [0, 0]);
        }
        assert_eq!(glass.position(), 100);
        assert!(glass.slots().iter().all(|s| s.visible.is_none()));
        glass.update(cfg, 0.2, 1, [0, 0]);
        assert_eq!(glass.position(), 100);
        glass.update(cfg, 0.01, 2, [0, 0]);
        assert_eq!(glass.position(), 99);
        for _ in 0..110 {
            glass.update(cfg, 0.01, 0, [0, 0]);
        }
        assert_eq!(glass.position(), 0);
        glass.update(cfg, 55., 0, [0, 0]);
        for _ in 0..10 {
            glass.update(cfg, 0.01, 0, [100, 0]);
        }
        assert!(
            glass
                .slots()
                .iter()
                .any(|s| s.visible == Some(Precipitation::Rain))
        );
        glass.update(cfg, 100., 0, [0, 0]);
        assert!(glass.slots().iter().all(|s| s.visible.is_none()));
    }
}
