//! Stack effects and numeric domain rules from
//! `reference/OpenBVE-master/source/OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs`
//! and `reference/OpenBVE-master/source/OpenBveApi/Math/Extensions.cs`.
//! Unlike Studio's preview evaluator, both conditional branches execute and
//! the result of the previous tick remains available via `value`.
use super::{FunctionScriptProgram, Instruction::*, ScriptHost, ScriptRandom};

/// Per-instance state. Reuse with the same program to avoid reallocating
/// the stack on every tick. Seeding provides reproducible replay.
#[derive(Debug, Clone)]
pub struct ScriptState {
    pub last_result: f64,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    stack: Vec<f64>,
    fixed: Vec<(usize, f64)>,
    seed: i32,
    random: Option<Box<ScriptRandom>>,
}
impl Default for ScriptState {
    fn default() -> Self {
        Self::seeded(0)
    }
}
impl ScriptState {
    pub fn seeded(seed: i32) -> Self {
        Self {
            last_result: 0.,
            minimum: None,
            maximum: None,
            stack: Vec::new(),
            fixed: Vec::new(),
            seed,
            random: None,
        }
    }
}
fn boolean(test: bool) -> f64 {
    if test { 1. } else { 0. }
}
fn divide(a: f64, b: f64) -> f64 {
    if b == 0. { 0. } else { a / b }
}
fn tangent(x: f64) -> f64 {
    let c = x / std::f64::consts::PI;
    let d = c - c.floor() - 0.5;
    if d.abs() <= x.abs().floor() * 1.38462643383279E-16 {
        0.
    } else {
        x.tan()
    }
}

impl FunctionScriptProgram {
    /// Execute a verified program. The last result is saved before clipping.
    pub fn evaluate(&self, host: &mut impl ScriptHost, state: &mut ScriptState, delta: f64) -> f64 {
        let s = &mut state.stack;
        s.clear();
        s.reserve(self.max_stack);
        for (pc, &op) in self.instructions.iter().enumerate() {
            // Compilation proves that the required operands are on the stack.
            let len = s.len();
            match op {
                Constant(n) => s.push(n),
                Pi => s.push(std::f64::consts::PI),
                Value => s.push(state.last_result),
                Delta => s.push(delta),
                Query(v) => {
                    let index = if v.indexed() {
                        s.pop().map(|x| x.round_ties_even() as i32)
                    } else {
                        None
                    };
                    s.push(host.query(v, index));
                }
                Copy => s.push(s[len - 1]),
                Swap => s.swap(len - 1, len - 2),
                MultiplyAdd | Conditional => {
                    let (a, b, c) = (s[len - 3], s[len - 2], s[len - 1]);
                    s.truncate(len - 3);
                    s.push(if op == MultiplyAdd {
                        a * b + c
                    } else if a != 0. {
                        b
                    } else {
                        c
                    });
                }
                _ => {
                    let count = op.args();
                    let x = s[len - count];
                    let y = s[len - 1];
                    let result = match op {
                        Add => x + y,
                        Subtract => x - y,
                        Multiply => x * y,
                        Divide => divide(x, y),
                        Negate => -x,
                        Reciprocal => divide(1., x),
                        Increment => x + 1.,
                        Decrement => x - 1.,
                        Power if y < 0. => 0.,
                        Power => x.powf(y),
                        Random | RandomInt => host
                            .random()
                            .unwrap_or_else(|| {
                                state.random.get_or_insert_with(|| {
                                    Box::new(ScriptRandom::seeded(state.seed))
                                })
                            })
                            .draw(x, y, op == RandomInt),
                        FixedRandom | FixedRandomInt => {
                            if let Some((_, v)) = state.fixed.iter().find(|(i, _)| *i == pc) {
                                *v
                            } else {
                                let v = state
                                    .random
                                    .get_or_insert_with(|| {
                                        Box::new(ScriptRandom::seeded(state.seed))
                                    })
                                    .draw(x, y, op == FixedRandomInt);
                                state.fixed.push((pc, v));
                                v
                            }
                        }
                        Quotient => divide(x, y).floor(),
                        Mod if y == 0. => 0.,
                        Mod => x - y * (x / y).floor(),
                        Floor => x.floor(),
                        Ceiling => x.ceil(),
                        Round => x.round_ties_even(),
                        Min => {
                            if x < y {
                                x
                            } else {
                                y
                            }
                        }
                        Max => {
                            if x > y {
                                x
                            } else {
                                y
                            }
                        }
                        Abs => x.abs(),
                        Sign => {
                            if x == 0. {
                                0.
                            } else {
                                x.signum()
                            }
                        }
                        Exp => x.exp(),
                        Log if x <= 0. => 0.,
                        Log => x.ln(),
                        Sqrt if x < 0. => 0.,
                        Sqrt => x.sqrt(),
                        Sin => x.sin(),
                        Cos => x.cos(),
                        Tan => tangent(x),
                        Asin => x.asin(),
                        Acos => x.acos(),
                        Atan => x.atan(),
                        Atan2 => x.atan2(y),
                        Equal => boolean(x == y),
                        Unequal => boolean(x != y),
                        Less => boolean(x < y),
                        Greater => boolean(x > y),
                        LessEqual => boolean(x <= y),
                        GreaterEqual => boolean(x >= y),
                        Not => boolean(x == 0.),
                        And => boolean(x != 0. && y != 0.),
                        Or => boolean(x != 0. || y != 0.),
                        Nand => boolean(x == 0. || y == 0.),
                        Nor => boolean(x == 0. && y == 0.),
                        Xor => boolean((x != 0.) ^ (y != 0.)),
                        Constant(_) | Pi | Delta | Value | Query(_) | Swap | Copy | MultiplyAdd
                        | Conditional => continue,
                    };
                    s.truncate(len - count);
                    s.push(result);
                }
            }
        }
        let value = s[0];
        state.last_result = value;
        if let Some(min) = state.minimum
            && value < min
        {
            return min;
        }
        if let Some(max) = state.maximum
            && value > max
        {
            return max;
        }
        value
    }
}
