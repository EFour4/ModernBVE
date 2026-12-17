//! Host random stream used by `MathRandom` and `MathRandomInt` in
//! `reference/OpenBVE-master/source/OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs`.
//! The source in `reference/OpenBVE-master/source/OpenBveApi/System/Hosts/HostInterface.cs`
//! owns one System.Random. This implements seeded System.Random's CompatPrng
//! (checked against the installed .NET runtime and the C# reference traces).
//! The original performs unchecked 32-bit arithmetic, including in initialization.

#[derive(Clone, Debug)]
pub struct ScriptRandom {
    samples: [i32; 56],
    left: usize,
    right: usize,
}

impl ScriptRandom {
    /// Replay with the same seed as a .NET System.Random instance.
    pub fn seeded(seed: i32) -> Self {
        let mut samples = [0_i32; 56];
        let mut a = 161803398 - seed.saturating_abs();
        samples[55] = a;
        let mut b = 1;
        for i in 1..55 {
            let j = 21 * i % 55;
            samples[j] = b;
            b = difference(a, b);
            a = samples[j];
        }
        for _ in 0..4 {
            for i in 1..=55 {
                samples[i] = difference(samples[i], samples[1 + (i + 30) % 55]);
            }
        }
        Self {
            samples,
            left: 0,
            right: 21,
        }
    }

    fn sample(&mut self) -> i32 {
        self.left = self.left % 55 + 1;
        self.right = self.right % 55 + 1;
        let n = difference(self.samples[self.left], self.samples[self.right]);
        let next = if n == i32::MAX { n - 1 } else { n };
        self.samples[self.left] = next;
        next
    }

    /// System.Random.NextDouble for train dynamics and other host events.
    pub fn next_double(&mut self) -> f64 {
        self.draw(0., 1., false)
    }

    pub(crate) fn draw(&mut self, min: f64, max: f64, integer: bool) -> f64 {
        let (lo, hi) = if integer {
            (f64::from(min as i32), f64::from(max as i32))
        } else {
            (min, max)
        };
        if integer && hi < lo {
            return 0.;
        }
        let width = hi - lo;
        let n = self.sample();
        let unit = if integer && width > f64::from(i32::MAX) {
            let signed = if self.sample() % 2 == 0 { -n } else { n };
            (f64::from(signed) + 2147483646.) / 4294967293.
        } else {
            f64::from(n) * (1. / f64::from(i32::MAX))
        };
        let offset = unit * width;
        lo + if integer { offset.floor() } else { offset }
    }
}

fn difference(a: i32, b: i32) -> i32 {
    let n = a.wrapping_sub(b);
    if n < 0 { n + i32::MAX } else { n }
}
