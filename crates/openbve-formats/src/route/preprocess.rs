//! Route expression preprocessing and CSV / RW command normalization.
//!
//! Adapted from Studio bve-core/src/route.rs (see LICENSE-Studio-MIT).
//! Plugins/Route.CsvRw/CsvRwRouteParser.Preprocess.cs scans directives
//! right-to-left and draws from System.Random even for single-file includes.
//! Expression.cs and CsvRwRouteParser.Functions.cs define the RW and CSV syntax.

use crate::{
    DiagnosticWarning, FormatError, encoding::read_text, numeric::number, script::ScriptRandom,
    vfs::combine_file,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// Lowercase and qualified. Texture.* shares structure.*. Background.X
    /// and .Aspect become structure.backgroundx and structure.backgroundaspect.
    /// Timetable(i).Day and .Night become train.timetableday and train.timetablenight.
    pub name: String,
    /// Only explicitly supplied indices (the simulator defaults absent ones to zero).
    pub indices: Vec<i32>,
    pub args: Vec<String>,
    /// Metres, zero for commands before the first position.
    pub position: f64,
    pub path: PathBuf,
    pub line: usize,
    /// One-based expression ordinal within its source line.
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreprocessedRoute {
    pub commands: Vec<Command>,
    pub warnings: Vec<DiagnosticWarning>,
    pub unit_of_length: Vec<f64>,
    pub is_rw: bool,
    /// Range of explicit position markers, including those without commands.
    pub first_position: Option<f64>,
    pub last_position: Option<f64>,
}

/// NumberFormats.TryParseDoubleVb6 with unit factors. A single component
/// uses the last unit. Compound lengths align their units at the right.
pub fn parse_length(value: &str, units: &[f64]) -> Option<f64> {
    length(value, units, number)
}

fn length(value: &str, units: &[f64], component: fn(&str) -> Option<f64>) -> Option<f64> {
    let value = value.trim();
    let last = units.last()?;
    if value.contains(',')
        && !value.contains(':')
        && let Some(v) = decimal(&value.replace(',', ""))
    {
        let result = v * last;
        return result.is_finite().then_some(result);
    }
    let fields = value.split(':');
    let start = units.len().checked_sub(fields.clone().count())?;
    let mut total = 0.;
    for (field, factor) in fields.zip(units.get(start..)?) {
        total += component(field.trim())? * factor;
    }
    total.is_finite().then_some(total)
}

fn decimal(value: &str) -> Option<f64> {
    value.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn integer(value: &str) -> Option<i32> {
    number(value)
        .filter(|v| (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(v))
        .map(|v| v.round_ties_even() as i32)
}

#[derive(Debug)]
struct Expression {
    path: PathBuf,
    line: usize,
    column: usize,
    offset: f64,
    text: String,
}

impl Expression {
    fn error(&self, message: impl Into<String>) -> FormatError {
        FormatError::parse(&self.path, self.line, self.column, message)
    }
    fn warning(&self, message: impl Into<String>) -> DiagnosticWarning {
        DiagnosticWarning {
            path: self.path.clone(),
            line: self.line,
            column: self.column,
            message: message.into(),
        }
    }
}

struct Branch {
    parent_active: bool,
    active: bool,
    taken: bool,
    saw_else: bool,
}

struct Expander<'a> {
    root: &'a Path,
    rw: bool,
    random: &'a mut ScriptRandom,
    substitutions: HashMap<i32, String>,
    branches: Vec<Branch>,
    files: Vec<PathBuf>,
    remaining_bytes: usize,
    description: String,
    expressions: Vec<Expression>,
    warnings: Vec<DiagnosticWarning>,
}

/// Expand a decoded route with a reproducible .NET host seed. Includes are
/// resolved against the main route directory and decoded independently.
pub fn preprocess(path: &Path, text: &str, seed: i32) -> Result<PreprocessedRoute, FormatError> {
    preprocess_with_random(path, text, &mut ScriptRandom::seeded(seed))
}

/// Variant sharing a host stream with other loaders and FunctionScripts.
pub fn preprocess_with_random(
    path: &Path,
    text: &str,
    random: &mut ScriptRandom,
) -> Result<PreprocessedRoute, FormatError> {
    let mut state = Expander {
        root: path.parent().unwrap_or(Path::new(".")),
        rw: path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rw")),
        random,
        substitutions: HashMap::new(),
        branches: Vec::new(),
        files: Vec::new(),
        remaining_bytes: 256 * 1024 * 1024,
        description: String::new(),
        expressions: Vec::new(),
        warnings: Vec::new(),
    };
    state.expand(path, text, 0.)?;
    if !state.branches.is_empty() {
        return Err(FormatError::parse(
            path,
            text.lines().count().max(1),
            1,
            "missing $EndIf",
        ));
    }
    normalize(path, state)
}

// Find the first top-level character. RW comments before '=' are stripped
// here, comments in assignment values are stripped when splitting arguments.
fn outside(input: &str, delimiter: impl Fn(char) -> bool) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, ch) in input.char_indices() {
        if depth == 0 && delimiter(ch) {
            return Some(index);
        }
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn closing(input: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

impl Expander<'_> {
    fn expand(&mut self, path: &Path, text: &str, offset: f64) -> Result<(), FormatError> {
        let mut description = self.rw && self.files.is_empty();
        self.files.push(path.to_owned());
        let separator = if self.rw { '@' } else { ',' };
        let clean = text
            .trim_start_matches('\u{feff}')
            .replace('\0', "")
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        for (line, mut raw) in clean.lines().enumerate() {
            if self.rw
                && let Some(i) = outside(raw, |c| matches!(c, ';' | '='))
                && raw[i..].starts_with(';')
            {
                raw = raw[..i].trim_end();
            }
            if description {
                if (raw.starts_with('[') && raw.contains(']')) || raw.starts_with('$') {
                    description = false;
                } else {
                    self.description.push_str(raw);
                    self.description.push('\n');
                    continue;
                }
            }
            let mut column = 0;
            loop {
                column += 1;
                let end = outside(raw, |c| c == separator).unwrap_or(raw.len());
                let value = raw[..end].trim();
                if !value.is_empty() && !value.starts_with(';') {
                    let mut expr = Expression {
                        path: path.to_owned(),
                        line: line + 1,
                        column,
                        offset,
                        text: value.to_owned(),
                    };
                    if !self.control(&mut expr)? {
                        expr.text = expr.text.trim().to_owned();
                        if !expr.text.is_empty() && !expr.text.starts_with(';') {
                            self.remaining_bytes = self
                                .remaining_bytes
                                .checked_sub(expr.text.len() + std::mem::size_of::<Expression>())
                                .ok_or_else(|| expr.error("route expansion limit exceeded"))?;
                            self.expressions.push(expr);
                        }
                    }
                }
                if end == raw.len() {
                    break;
                }
                raw = &raw[end + 1..];
            }
        }
        self.files.pop();
        Ok(())
    }

    fn control(&mut self, expr: &mut Expression) -> Result<bool, FormatError> {
        let directive = expr
            .text
            .split(['(', ' ', '\t'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let active = self.branches.last().is_none_or(|b| b.active);
        match directive.as_str() {
            "$if" => {
                let taken = active && self.condition(expr)?;
                self.branches.push(Branch {
                    parent_active: active,
                    active: taken,
                    taken,
                    saw_else: false,
                });
            }
            "$else" | "$elseif" => {
                let mut branch = self
                    .branches
                    .pop()
                    .ok_or_else(|| expr.error("unmatched $Else or $ElseIf"))?;
                if branch.saw_else {
                    return Err(expr.error("duplicate $Else"));
                }
                branch.saw_else = directive == "$else";
                branch.active = branch.parent_active
                    && !branch.taken
                    && (branch.saw_else || self.condition(expr)?);
                branch.taken |= branch.active;
                self.branches.push(branch);
            }
            "$endif" => {
                self.branches
                    .pop()
                    .ok_or_else(|| expr.error("unmatched $EndIf"))?;
            }
            _ if !active => {}
            "$include" => {
                self.inline(expr)?;
                self.include(expr, argument(expr)?)?;
            }
            _ => {
                self.inline(expr)?;
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn condition(&mut self, expr: &mut Expression) -> Result<bool, FormatError> {
        self.inline(expr)?;
        decimal(argument(expr)?)
            .map(|v| v != 0.)
            .ok_or_else(|| expr.error("non-numeric $If condition"))
    }

    fn inline(&mut self, expr: &mut Expression) -> Result<(), FormatError> {
        let mut before = expr.text.len();
        while let Some(start) = expr.text[..before].rfind('$') {
            before = start;
            let suffix = &expr.text[start + 1..];
            let Some(open) = suffix.find('(') else {
                continue;
            };
            let name = suffix[..open].trim_end().to_ascii_lowercase();
            match name.as_str() {
                "chr" | "chruni" | "chrascii" | "sub" | "rnd" => {}
                "if" | "elseif" | "else" | "endif" | "include" if start == 0 => continue,
                "if" | "elseif" | "else" | "endif" | "include" => {
                    return Err(expr.error("nested control statement"));
                }
                _ => {
                    if name.chars().all(char::is_alphanumeric) {
                        self.warnings
                            .push(expr.warning(format!("unknown directive ${name}")));
                    }
                    continue;
                }
            }
            let call = &suffix[open..];
            let close = closing(call).ok_or_else(|| expr.error(format!("unclosed ${name}")))?;
            let arg = call[1..close].trim();
            let mut end = start + open + close + 2;
            let invalid = || expr.error(format!("invalid argument for ${name}: {arg}"));
            let replacement = match name.as_str() {
                "rnd" => {
                    let low = integer(arg).ok_or_else(invalid)?;
                    if let Some((_, upper)) = arg.split_once(';') {
                        let high = integer(upper).ok_or_else(invalid)?;
                        let width = high.wrapping_sub(low).wrapping_add(1);
                        low.wrapping_add(
                            (self.random.draw(0., 1., false) * f64::from(width)).floor() as i32,
                        )
                        .to_string()
                    } else {
                        self.warnings
                            .push(expr.warning("$Rnd expects two arguments"));
                        low.to_string()
                    }
                }
                "sub" => {
                    let index = integer(arg).filter(|i| *i >= 0).ok_or_else(invalid)?;
                    if let Some(value) = expr.text[end..].trim_start().strip_prefix('=') {
                        let n = outside(value, |c| c == ')').unwrap_or(value.len());
                        self.substitutions
                            .insert(index, value[..n].trim().to_owned());
                        end = expr.text.len() - value.len() + n;
                        String::new()
                    } else {
                        self.substitutions
                            .get(&index)
                            .ok_or_else(|| expr.error(format!("undefined $Sub({index})")))?
                            .clone()
                    }
                }
                _ => {
                    let c = integer(arg)
                        .and_then(|v| char::from_u32(v as u32))
                        .filter(|c| name != "chrascii" || c.is_ascii())
                        .ok_or_else(invalid)?;
                    c.to_string()
                }
            };
            if expr.text.len() - (end - start) + replacement.len() > 8 * 1024 * 1024 {
                return Err(expr.error("route expression expansion limit exceeded"));
            }
            expr.text.replace_range(start..end, &replacement);
        }
        Ok(())
    }

    fn include(&mut self, expr: &Expression, argument: &str) -> Result<(), FormatError> {
        let mut candidates = Vec::new();
        let mut fields = argument.split(';').map(str::trim);
        let mut total = 0.;
        while let Some(file) = fields.next() {
            let (name, offset) = if let Some((name, value)) = file.split_once(':') {
                (
                    name.trim_end(),
                    decimal(value).ok_or_else(|| expr.error("invalid include offset"))?,
                )
            } else {
                (file, 0.)
            };
            let weight = match fields.next() {
                None => 1.,
                Some(v) => number(v)
                    .filter(|w| *w > 0.)
                    .ok_or_else(|| expr.error("invalid include weight"))?,
            };
            total += weight;
            let path = combine_file(self.root, name)?.0;
            if !path.is_file() {
                return Err(expr.error(format!("include file does not exist: {}", path.display())));
            }
            candidates.push((path, offset + expr.offset, total));
        }
        let draw = self.random.draw(0., total, false);
        let (path, offset, _) = candidates
            .into_iter()
            .find(|(_, _, w)| draw < *w)
            .ok_or_else(|| expr.error("invalid include weight total"))?;
        if !offset.is_finite() || self.files.len() >= 64 || self.files.contains(&path) {
            return Err(expr.error("recursive include, nesting limit or offset overflow"));
        }
        self.remaining_bytes = self
            .remaining_bytes
            .checked_sub(256)
            .ok_or_else(|| expr.error("too many includes"))?;
        let content = read_text(&path, None)?;
        self.expand(&path, &content.text, offset)
    }
}

fn argument(expr: &Expression) -> Result<&str, FormatError> {
    expr.text
        .split_once('(')
        .and_then(|(_, args)| args.strip_suffix(')'))
        .map(str::trim)
        .ok_or_else(|| expr.error("expected parenthesized directive"))
}

// Keep positions unevaluated until Options.UnitOfLength has been read, even
// when an included expression precedes the declaration.
enum Item {
    Position(Expression),
    Command(Command),
}

fn normalize(path: &Path, mut state: Expander<'_>) -> Result<PreprocessedRoute, FormatError> {
    let mut section = String::new();
    let mut prefix = false;
    let mut items = Vec::new();
    let mut units = vec![1.];
    if !state.description.trim().is_empty() {
        items.push(Item::Command(Command {
            name: "route.comment".into(),
            args: vec![state.description.trim().to_owned()],
            indices: Vec::new(),
            position: 0.,
            path: path.to_owned(),
            line: 1,
            column: 1,
        }));
    }
    for expr in state.expressions {
        let raw = &expr.text;
        if let Some(s) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = match s.trim().to_ascii_lowercase().as_str() {
                "object" => "structure".to_owned(),
                "railway" => "track".to_owned(),
                other => other.to_owned(),
            };
            prefix = true;
            continue;
        }
        if (!state.rw || section == "track")
            && raw.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.'))
            && raw.split(':').all(|v| decimal(v).is_some())
        {
            items.push(Item::Position(expr));
            continue;
        }
        let (head, values) = split_command(raw, state.rw && prefix, &section);
        // CsvRwRouteParser skips stray periods before applying the current namespace.
        if head == "." && values.trim().is_empty() {
            continue;
        }
        let separator = if state.rw { ',' } else { ';' };
        let values = if state.rw {
            values.split(';').next().unwrap_or_default()
        } else {
            values
        };
        let args: Vec<_> = values
            .split_terminator(separator)
            .map(|s| s.trim().to_owned())
            .collect();
        if head == "with" {
            section = args
                .first()
                .map(|v| v.to_ascii_lowercase())
                .unwrap_or_default();
            prefix = false;
            continue;
        }
        let qualified = if head.starts_with('.') {
            format!("{section}{head}")
        } else if prefix {
            format!("{section}.{head}")
        } else {
            head
        };
        let Some((name, indices)) = normalize_name(&qualified) else {
            state
                .warnings
                .push(expr.warning(format!("invalid command index in {qualified}")));
            continue;
        };
        if name == "options.unitoflength" {
            if args.is_empty() {
                state
                    .warnings
                    .push(expr.warning("Options.UnitOfLength requires at least one factor"));
            } else {
                units = args
                    .iter()
                    .enumerate()
                    .map(|(i, arg)| match number(arg) {
                        Some(factor) if factor > 0. => factor,
                        _ => {
                            state
                                .warnings
                                .push(expr.warning(format!("invalid length unit {arg}")));
                            if i + 1 == args.len() { 1. } else { 0. }
                        }
                    })
                    .collect();
            }
        }
        items.push(Item::Command(Command {
            name,
            indices,
            args,
            position: 0.,
            path: expr.path,
            line: expr.line,
            column: expr.column,
        }));
    }
    let mut result = PreprocessedRoute {
        commands: Vec::new(),
        warnings: state.warnings,
        unit_of_length: units,
        is_rw: state.rw,
        first_position: None,
        last_position: None,
    };
    let mut position = 0.;
    for item in items {
        match item {
            Item::Position(expr) => {
                if let Some(p) = length(&expr.text, &result.unit_of_length, decimal)
                    .map(|v| v + expr.offset)
                    .filter(|v| *v >= 0. && v.is_finite())
                {
                    position = p;
                    result.first_position = Some(result.first_position.map_or(p, |v| v.min(p)));
                    result.last_position = Some(result.last_position.map_or(p, |v| v.max(p)));
                } else {
                    result
                        .warnings
                        .push(expr.warning(format!("invalid track position {}", expr.text)));
                }
            }
            Item::Command(mut c) => {
                c.position = position;
                result.commands.push(c);
            }
        }
    }
    result
        .commands
        .sort_by(|a, b| a.position.total_cmp(&b.position));
    Ok(result)
}

fn split_command<'a>(input: &'a str, rw_assignment: bool, section: &str) -> (String, &'a str) {
    if rw_assignment && let Some((key, value)) = input.split_once('=') {
        let key = if matches!(section, "signal" | "cycle")
            && let Some(index) = number(key)
        {
            let cmd = if section == "cycle" {
                ".ground"
            } else {
                ".void"
            };
            format!("{cmd}({index})")
        } else {
            key.trim().to_ascii_lowercase()
        };
        return (key, unparenthesize(value));
    }

    // A final (group) is the argument list, an earlier group followed by
    // a suffix or argument list supplies indices. Spaces may precede either.
    let end = outside(input, |ch| ch.is_whitespace() || ch == '(').unwrap_or(input.len());
    let mut key = input[..end].trim_end_matches(';').to_ascii_lowercase();
    let mut tail = input[end..].trim_start();
    if tail.starts_with('(')
        && let Some(close) = closing(tail)
    {
        let rest = tail[close + 1..].trim_start();
        if !rest.is_empty() {
            key.push_str(&tail[..=close]);
            tail = rest;
            if tail.starts_with('.') {
                let end = outside(tail, |ch| ch.is_whitespace() || ch == '(').unwrap_or(tail.len());
                key.push_str(&tail[..end].to_ascii_lowercase());
                tail = &tail[end..];
            }
        }
    }
    (key, unparenthesize(tail))
}

fn unparenthesize(input: &str) -> &str {
    let s = input.trim();
    s.strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(s)
}

fn normalize_name(input: &str) -> Option<(String, Vec<i32>)> {
    let mut indices = Vec::new();
    let mut key = input.replace(".void", "");
    if let Some((before, rest)) = key.split_once('(') {
        let (list, after) = rest.split_once(')')?;
        if before != "route.comment" || !list.eq_ignore_ascii_case("c") {
            for value in list.splitn(2, ';') {
                indices.push(if value.trim().is_empty() {
                    0
                } else {
                    integer(value)?
                });
            }
        }
        key = format!("{}{after}", before.trim_end());
    }
    if let Some(name) = key.strip_prefix("texture.") {
        key = format!("structure.{name}");
    }
    if let Some(name) = key.strip_suffix(".load")
        && (name.starts_with("structure.")
            || name.starts_with("train.timetable")
            || name == "signal")
    {
        key = name.to_owned();
    }
    if let Some(name) = key.strip_suffix(".params")
        && name.starts_with("cycle.")
    {
        key = name.to_owned();
    }
    let normalized = match key.as_str() {
        "structure.back" => "structure.background",
        "structure.background.x" | "structure.back.x" | "structure.backx" => {
            "structure.backgroundx"
        }
        "structure.background.aspect" | "structure.back.aspect" | "structure.backaspect" => {
            "structure.backgroundaspect"
        }
        "train.timetable.day" => "train.timetableday",
        "train.timetable.night" => "train.timetablenight",
        "train.flange.set" => "train.flange",
        "train.run.set" => "train.run",
        "route.signal.set" => "route.signal",
        "route.runinterval" | "train.runinterval" => "train.interval",
        "train.gauge" => "route.gauge",
        _ => return Some((key, indices)),
    };
    Some((normalized.to_owned(), indices))
}
