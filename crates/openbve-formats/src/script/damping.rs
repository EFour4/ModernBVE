//! Closed-form damped rotation, including the strict retarget time threshold
//! from `reference/OpenBVE-master/source/OpenBveApi/Objects/Damping.cs`.
use crate::FormatError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Damping {
    frequency: f64,
    ratio: f64,
    natural_time: f64,
    damped: f64,
    original: f64,
    derivative: f64,
    target: f64,
    current: f64,
    time: f64,
}
impl Damping {
    pub fn new(frequency: f64, ratio: f64) -> Result<Self, FormatError> {
        if !frequency.is_finite() || !ratio.is_finite() || frequency < 0. || ratio < 0. {
            return Err(FormatError::Invalid(
                "damping parameters must be finite and nonnegative".into(),
            ));
        }
        Ok(Self {
            frequency,
            ratio,
            natural_time: if frequency == 0. { 0. } else { 1. / frequency },
            damped: if ratio == 1. {
                frequency
            } else {
                frequency * (1. - ratio * ratio).abs().sqrt()
            },
            original: 0.,
            derivative: 0.,
            target: 0.,
            current: 0.,
            time: 0.,
        })
    }
    pub fn frequency(self) -> f64 {
        self.frequency
    }
    pub fn ratio(self) -> f64 {
        self.ratio
    }

    fn response(self) -> (f64, f64) {
        let (w, d, r, v, t) = (
            self.frequency,
            self.damped,
            self.ratio,
            self.derivative,
            self.time,
        );
        if w == 0. {
            return (1., 0.);
        }
        if r == 0. {
            let (s, c) = (w * t).sin_cos();
            return (c + v * s / w, v * c - w * s);
        }
        let decay = (-r * w * t).exp();
        if r == 1. {
            return (decay * (1. + (v + w) * t), decay * (v - w * (w + v) * t));
        }
        let angle = d * t;
        let (s, c, sign) = if r < 1. {
            (angle.sin(), angle.cos(), -1.)
        } else {
            (angle.sinh(), angle.cosh(), 1.)
        };
        let value = decay * (c + (v + w * r) / d * s);
        let derivative = decay * (d * v * c + (sign * d * d - r * w * (r * w + v)) * s) / d;
        (value, derivative)
    }

    /// Evaluate before advancing the timer. Disabling resets the three angle
    /// fields but preserves the accumulated time and the original derivative.
    pub fn update(&mut self, elapsed: f64, target: f64, enabled: bool) -> f64 {
        if !enabled {
            self.current = target;
            self.original = target;
            self.target = target;
            return target;
        }
        if self.time > self.natural_time {
            let (_, v) = self.response();
            let a = self.target - self.original;
            self.original = self.current;
            self.target = target;
            let b = self.target - self.original;
            self.derivative = v * if b == 0. { 1. } else { a / b };
            if self.natural_time > 0. {
                self.time %= self.natural_time;
            }
        }
        let (value, _) = self.response();
        self.current = self.target * (1. - value) + self.original * value;
        self.time += elapsed.clamp(0., 1.);
        self.current
    }
}
