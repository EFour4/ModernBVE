//! Postfix rules in GetOptimizedPostfixNotation from
//! `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/FunctionScript.Notation.cs`.
//! Ordering is observable, e.g. double negation of a variable returns the
//! unmodified value, while the same expression with a literal returns 0 or 1.

use super::Instruction::{self, *};

fn fold(x: f64, y: f64, op: Instruction) -> Option<f64> {
    Some(match op {
        Add => x + y,
        Subtract => x - y,
        Multiply => x * y,
        Divide if y != 0. => x / y,
        Equal => f64::from(x == y),
        Unequal => f64::from(x != y),
        Less => f64::from(x < y),
        Greater => f64::from(x > y),
        LessEqual => f64::from(x <= y),
        GreaterEqual => f64::from(x >= y),
        _ => return None,
    })
}

pub(super) fn optimize(input: Vec<Instruction>) -> Vec<Instruction> {
    let mut out = Vec::with_capacity(input.len());
    for op in input {
        let n = out.len();
        match (out.as_slice(), op) {
            ([.., Swap], Swap)
            | ([.., Negate], Negate)
            | ([.., Reciprocal], Reciprocal)
            | ([.., Not], Not) => {
                out.pop();
            }
            ([.., Constant(_), Constant(_)], Swap) => {
                // The original compiler swaps the literals AND retains the opcode.
                out.swap(n - 1, n - 2);
                out.push(Swap);
            }
            ([.., Divide], Floor) => out[n - 1] = Quotient,
            ([.., prev], Not) => {
                out[n - 1] = match prev {
                    Constant(a) => Constant(f64::from(*a == 0.)),
                    Equal => Unequal,
                    Unequal => Equal,
                    Less => GreaterEqual,
                    Greater => LessEqual,
                    LessEqual => Greater,
                    GreaterEqual => Less,
                    _ => {
                        out.push(op);
                        continue;
                    }
                };
            }
            ([.., Constant(x)], Negate) => out[n - 1] = Constant(-x),
            ([.., Constant(x)], Increment) => out[n - 1] = Constant(x + 1.),
            ([.., Constant(x)], Decrement) => out[n - 1] = Constant(x - 1.),
            ([.., Constant(x)], Reciprocal) => {
                out[n - 1] = Constant(if *x == 0. { 0. } else { 1. / x })
            }
            ([.., Constant(x), Constant(y)], _) if let Some(value) = fold(*x, *y, op) => {
                out[n - 2] = Constant(value);
                out.pop();
            }
            (
                [
                    ..,
                    Constant(a),
                    prev @ (Add | Subtract | MultiplyAdd),
                    Constant(b),
                ],
                Add | Subtract,
            ) => {
                let lhs = if *prev == Subtract { -*a } else { *a };
                let rhs = if op == Subtract { -*b } else { *b };
                let combine = if *prev == MultiplyAdd {
                    MultiplyAdd
                } else {
                    Add
                };
                out.truncate(n - 3);
                out.extend([Constant(lhs + rhs), combine]);
            }
            ([.., Multiply, Constant(b)], Add | Subtract) => {
                out[n - 2] = Constant(if op == Add { *b } else { -*b });
                out[n - 1] = MultiplyAdd;
            }
            ([.., Constant(a), Multiply, Constant(b)], Multiply | Divide)
                if op == Multiply || *b != 0. =>
            {
                out[n - 3] = Constant(if op == Multiply { a * b } else { a / b });
                out.pop();
            }
            ([.., Constant(a), prev @ (Add | Subtract), Constant(b)], Multiply) => {
                let term = if *prev == Add { a * b } else { -a * b };
                let terms = [Constant(*b), Constant(term), MultiplyAdd];
                out[n - 3..].copy_from_slice(&terms);
            }
            ([.., Constant(c), Constant(a), MultiplyAdd, Constant(b)], Multiply) => {
                let terms = [Constant(c * b), Constant(a * b), MultiplyAdd];
                out.truncate(n - 4);
                out.extend(terms);
            }
            ([.., Constant(a), MultiplyAdd, Constant(b)], Multiply) => {
                let terms = [Multiply, Constant(*b), Constant(a * b), MultiplyAdd];
                out.truncate(n - 3);
                out.extend(terms);
            }
            _ => out.push(op),
        }
    }
    out
}
