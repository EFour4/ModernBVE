//! Optional variable-voltage, variable-frequency inverter data. BVE train.dat
//! specifies only acceleration and sound tables, so the caller supplies the
//! measured electrical and per-motor-car effort envelope when available.
use super::SimError;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InverterPoint {
    /// Absolute wheel speed (m/s).
    pub speed: f64,
    pub volts: f64,
    pub hertz: f64,
    /// Maximum available tractive effort in newtons.
    pub effort: f64,
}

#[derive(Clone, Debug)]
pub struct Inverter(Arc<[InverterPoint]>);

impl Inverter {
    pub fn new(points: Vec<InverterPoint>) -> Result<Self, SimError> {
        if points.is_empty()
            || points.windows(2).any(|w| w[1].speed <= w[0].speed)
            || points.iter().any(|p| {
                [p.speed, p.volts, p.hertz, p.effort]
                    .iter()
                    .any(|v| !v.is_finite() || *v < 0.)
            })
        {
            return Err(SimError::InvalidInverter);
        }
        Ok(Self(points.into()))
    }

    pub fn sample(&self, wheel_speed: f64) -> InverterPoint {
        let speed = wheel_speed.abs();
        let i = self.0.partition_point(|p| p.speed < speed);
        // Constructed nonempty, with i in 0..=len.
        let a = self.0[i.saturating_sub(1)];
        if i == 0 || i == self.0.len() {
            return a;
        }
        let b = self.0[i];
        let t = (speed - a.speed) / (b.speed - a.speed);
        let mix = |x: f64, y: f64| x + t * (y - x);
        InverterPoint {
            speed,
            volts: mix(a.volts, b.volts),
            hertz: mix(a.hertz, b.hertz),
            effort: mix(a.effort, b.effort),
        }
    }
}
