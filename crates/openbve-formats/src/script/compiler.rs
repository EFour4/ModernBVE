//! Lower infix and bracketed functions directly to verified stack instructions.
//! Source: `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/FunctionScript.Notation.cs`,
//! `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/FunctionScript.cs` and
//! `reference/OpenBVE-master/source/OpenBveApi/Interface/Time.cs`.
//! Adapted the scanner and function vocabulary from Studio bve-formats/src/function.rs.
//! The simulator splits multiplication and division at the *first* occurrence.
//! Inverse sine/cosine, atan2 and short math aliases extend the legacy vocabulary.

use super::{
    FunctionScriptProgram,
    Instruction::{self, *},
    Variable,
};
use crate::FormatError;
type Result<T> = std::result::Result<T, FormatError>;

impl Instruction {
    pub(super) fn args(self) -> usize {
        match self {
            Constant(_) | Pi | Delta | Value => 0,
            Query(v) => usize::from(v.indexed()),
            Negate | Reciprocal | Increment | Decrement | Floor | Ceiling | Round | Abs | Sign
            | Exp | Log | Sqrt | Sin | Cos | Tan | Asin | Acos | Atan | Not | Copy => 1,
            MultiplyAdd | Conditional => 3,
            _ => 2,
        }
    }
}

fn lookup(name: &str) -> Option<Instruction> {
    Some(match name {
        "value" => Value,
        "delta" => Delta,
        "pi" => Pi,
        "~" => Copy,
        "<>" => Swap,
        "+" | "plus" => Add,
        "-" | "subtract" => Subtract,
        "minus" => Negate,
        "*" | "times" => Multiply,
        "/" | "divide" => Divide,
        "reciprocal" => Reciprocal,
        "power" => Power,
        "++" => Increment,
        "--" => Decrement,
        "fma" => MultiplyAdd,
        "random" => Random,
        "randomint" => RandomInt,
        "quotient" => Quotient,
        "mod" => Mod,
        "floor" => Floor,
        "ceiling" | "ceil" => Ceiling,
        "round" => Round,
        "min" => Min,
        "max" => Max,
        "abs" => Abs,
        "sign" => Sign,
        "exp" => Exp,
        "log" | "ln" => Log,
        "sqrt" => Sqrt,
        "sin" => Sin,
        "cos" => Cos,
        "tan" => Tan,
        "arcsin" | "asin" => Asin,
        "arccos" | "acos" => Acos,
        "arctan" | "atan" => Atan,
        "arctan2" | "atan2" => Atan2,
        "==" | "equal" => Equal,
        "!=" | "unequal" => Unequal,
        "<" | "less" => Less,
        ">" | "greater" => Greater,
        "<=" | "lessequal" => LessEqual,
        ">=" | "greaterequal" => GreaterEqual,
        "?" | "if" => Conditional,
        "!" | "not" => Not,
        "&" | "and" => And,
        "|" | "or" => Or,
        "!&" => Nand,
        "!|" => Nor,
        "^" | "xor" => Xor,
        _ => Query(Variable::from_token(name)?),
    })
}

fn time_seconds(token: &str) -> Option<f64> {
    let (hours, ms) = token.split_once(':')?;
    let hours = hours.parse::<i32>().ok()?;
    if !ms.is_ascii() || ms.is_empty() {
        return None;
    }
    let (minutes, seconds) = ms.split_at(ms.len().min(2));
    let seconds = if seconds.is_empty() {
        0
    } else {
        seconds[..seconds.len().min(2)].parse::<u32>().ok()?
    };
    Some(
        f64::from(hours) * 3600.
            + f64::from(minutes.parse::<u32>().ok()?) * 60.
            + f64::from(seconds),
    )
}

fn operand(token: &str, prev: Option<&Instruction>) -> Result<Instruction> {
    if let Ok(n) = token.parse::<f64>()
        && n.is_finite()
    {
        return Ok(Constant(n));
    }
    if prev == Some(&Query(Variable::TimeSecondsSinceMidnight))
        && let Some(time) = time_seconds(token)
    {
        return Ok(Constant(time));
    }
    lookup(token)
        .ok_or_else(|| FormatError::Invalid(format!("unknown FunctionScript token {token:?}")))
}

impl FunctionScriptProgram {
    /// Compile a case-insensitive expression such as `if[speed > 0, 1, 0]`.
    pub fn infix(source: &str) -> Result<Self> {
        let tokens = scan(source)?;
        let mut parser = Parser {
            tokens: &tokens,
            output: Vec::new(),
        };
        parser.expr(0, 0)?;
        if let Some(t) = parser.peek() {
            return Err(FormatError::Invalid(format!("unexpected token {t:?}")));
        }
        Self::verify(parser.output)
    }

    pub fn rpn(source: &str) -> Result<Self> {
        let mut code = Vec::new();
        for t in source.split_whitespace() {
            let op = operand(&t.to_ascii_lowercase(), code.last())?;
            code.push(op);
        }
        Self::verify(code)
    }

    fn verify(instructions: Vec<Instruction>) -> Result<Self> {
        let instructions = super::optimizer::optimize(instructions);
        let mut depth = 0usize;
        let mut max_stack = 0;
        for (i, &op) in instructions.iter().enumerate() {
            let inputs = op.args();
            if depth < inputs {
                return Err(FormatError::Invalid(format!(
                    "stack underflow at instruction {i} ({op:?})"
                )));
            }
            if op == Less
                && i >= 2
                && instructions[i - 2] == Query(Variable::TrainCars)
                && let Constant(n) = instructions[i - 1]
                && n < 0.
            {
                return Err(FormatError::Invalid("negative car count comparison".into()));
            }
            depth = depth - inputs + if matches!(op, Copy | Swap) { 2 } else { 1 };
            max_stack = max_stack.max(depth);
        }
        if depth != 1 {
            return Err(FormatError::Invalid(format!(
                "expected one script result, got {depth}"
            )));
        }
        Ok(Self {
            instructions,
            max_stack,
        })
    }

    pub fn instructions(&self) -> &[Instruction] {
        &self.instructions
    }
    pub fn max_stack(&self) -> usize {
        self.max_stack
    }
}

/// Adapted from Studio's tokenize_function and scan_number. Keep colons
/// in time operands and reject extraneous characters without truncation.
fn scan(input: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut rest = input.trim_start();
    while !rest.is_empty() {
        let bytes = rest.as_bytes();
        let mut end = 1;
        match bytes[0] {
            b'a'..=b'z' | b'A'..=b'Z' => {
                while bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
                    end += 1;
                }
            }
            b'0'..=b'9' | b'.' => {
                while matches!(bytes.get(end), Some(b'0'..=b'9' | b'.' | b':')) {
                    end += 1;
                }
                if matches!(bytes.get(end), Some(b'e' | b'E')) {
                    end += 1;
                    if matches!(bytes.get(end), Some(b'+' | b'-')) {
                        end += 1;
                    }
                    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                        end += 1;
                    }
                }
            }
            b'!' | b'<' | b'>' | b'=' if bytes.get(1) == Some(&b'=') => end = 2,
            b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'&' | b'|' | b'^' | b'[' | b']'
            | b'(' | b')' | b',' => {}
            _ => {
                return Err(FormatError::Invalid(format!(
                    "invalid script character at byte {}",
                    input.len() - rest.len()
                )));
            }
        }
        tokens.push(rest[..end].to_ascii_lowercase());
        rest = rest[end..].trim_start();
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [String],
    output: Vec<Instruction>,
}
impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.first().map(String::as_str)
    }
    fn take(&mut self) -> Result<&'a str> {
        let (t, tail) = self
            .tokens
            .split_first()
            .ok_or_else(|| FormatError::Invalid("incomplete expression".into()))?;
        self.tokens = tail;
        Ok(t)
    }
    fn consume(&mut self, token: &str) -> bool {
        if self.peek() == Some(token) {
            self.tokens = &self.tokens[1..];
            true
        } else {
            false
        }
    }
    fn require(&mut self, token: &str) -> Result<()> {
        if self.consume(token) {
            Ok(())
        } else {
            Err(FormatError::Invalid(format!("missing {token} in script")))
        }
    }
    fn expr(&mut self, min: u8, nesting: u8) -> Result<()> {
        if nesting >= 96 {
            return Err(FormatError::Invalid(
                "script nesting exceeds 96 levels".into(),
            ));
        }
        let start = self.output.len();
        let t = self.take()?;
        match t {
            "(" => {
                self.expr(0, nesting + 1)?;
                self.require(")")?;
            }
            "!" | "-" | "+" => {
                self.expr(if t == "!" { 4 } else { 9 }, nesting + 1)?;
                if t != "+" {
                    self.output.push(if t == "!" { Not } else { Negate });
                }
            }
            name if self.consume("[") => self.call(name, nesting + 1)?,
            name => {
                let op = operand(name, self.output.last())?;
                if op.args() != 0 {
                    return Err(FormatError::Invalid(format!("missing arguments to {name}")));
                }
                self.output.push(op);
            }
        }
        while let Some(token) = self.peek() {
            let (binding, right) = match token {
                "|" => (1, 1),
                "^" => (2, 2),
                "&" => (3, 3),
                "==" | "!=" | "<" | ">" | "<=" | ">=" => (5, 6),
                "+" | "-" => (6, 7),
                "*" => (7, 7),
                "/" => (8, 8),
                _ => break,
            };
            if binding < min {
                break;
            }
            let op = operand(self.take()?, None)?;
            let rhs = self.output.len();
            self.expr(right, nesting + 1)?;
            self.emit_binary(op, start, rhs);
        }
        Ok(())
    }

    fn emit_binary(&mut self, op: Instruction, start: usize, rhs: usize) {
        // GetPostfixNotationFromFunctionNotation evaluates a trailing product
        // first for binary Plus, affecting both host queries and random draws.
        if op == Add && self.output.last() == Some(&Multiply) {
            self.output[start..].rotate_left(rhs - start);
        }
        self.output.push(op);
    }

    fn call(&mut self, name: &str, nesting: u8) -> Result<()> {
        let mut op = Variable::from_token(&format!("{name}index"))
            .map(Query)
            .or_else(|| lookup(name))
            .ok_or_else(|| FormatError::Invalid(format!("unknown function {name}")))?;
        let fold = matches!(op, Add | Multiply | And | Or | Xor);
        let mut count = 0usize;
        let start = self.output.len();
        if !self.consume("]") {
            loop {
                let arg = self.output.len();
                self.expr(0, nesting)?;
                count += 1;
                if fold && count >= 2 {
                    if count == 2 && self.peek() == Some("]") {
                        self.emit_binary(op, start, arg);
                    } else if count == 2 && matches!(op, And | Or | Xor) {
                        // Legacy multi-argument logical forms start with addition.
                        self.output.push(Add);
                    } else {
                        self.output.push(op);
                    }
                }
                if !self.consume(",") {
                    break;
                }
            }
            self.require("]")?;
        }
        if fold {
            if count == 0 {
                self.output
                    .push(Constant(if matches!(op, Multiply | And) { 1. } else { 0. }));
            }
        } else if op == Power {
            if count == 0 {
                self.output.push(Constant(1.));
            }
            self.output
                .extend(std::iter::repeat_n(Power, count.saturating_sub(1)));
        } else {
            if matches!(op, Random | RandomInt)
                && count == 3
                && self.output.last() == Some(&Constant(1.))
            {
                self.output.pop();
                op = if op == Random {
                    FixedRandom
                } else {
                    FixedRandomInt
                };
                count -= 1;
            }
            if op.args() != count || count == 0 || matches!(op, Copy | Swap) {
                return Err(FormatError::Invalid(format!(
                    "invalid argument count for {name}"
                )));
            }
            self.output.push(op);
        }
        Ok(())
    }
}
