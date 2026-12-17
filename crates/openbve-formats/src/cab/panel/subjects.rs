//! Panel2CfgParser.GetStackLanguageFromSubject, GetInfixFunction and
//! Formats.OpenBve.Block.GetEnumValue (digit selection).
use super::*;
fn digit(s: &str) -> (&str, Option<i32>) {
    if let Some((base, n)) = s.rsplit_once('d')
        && !n.is_empty()
        && n.bytes().all(|c| c.is_ascii_digit())
        && let Ok(n) = n.parse()
    {
        (base, Some(n))
    } else {
        (s, None)
    }
}
pub(super) fn select_digit(code: &str, n: i32) -> String {
    if n == 0 {
        format!("{code} floor 10 mod")
    } else {
        format!(
            "{code} ~ {} >= <> {} * floor 10 mod 10 ?",
            10_f64.powi(n),
            10_f64.powi(-n)
        )
    }
}
impl Element {
    fn subject_code(&self, c: CabContext) -> Result<String, FormatError> {
        let (s, d) = digit(&self.subject);
        let code = match s {
            "hour" | "min" | "sec" if self.kind == Needle => {
                let (time, period) = match s {
                    "hour" => ("0.000277777777777778 time *", 24),
                    "min" => ("0.0166666666666667 time *", 60),
                    _ => ("time", 60),
                };
                return Ok(if self.smoothed {
                    format!("{time} {period} mod")
                } else {
                    format!("{time} floor")
                });
            }
            "hour" => "0.000277777777777778 time * 24 mod floor".into(),
            "min" => "0.0166666666666667 time * 60 mod floor".into(),
            "sec" => "time 60 mod floor".into(),
            "acc" => "acceleration".into(),
            "motor" => "accelerationmotor".into(),
            "true" => "1".into(),
            "kmph" => "speedometer abs 3.6 *".into(),
            "mph" => "speedometer abs 2.2369362920544 *".into(),
            "ms" => "speedometer abs".into(),
            "locobrakecylinder" => format!("{} brakecylinderindex 0.001 *", c.driver),
            "locobrakepipe" => format!("{} brakepipeindex 0.001 *", c.driver),
            "bc" => "brakecylinder 0.001 *".into(),
            "mr" => "mainreservoir 0.001 *".into(),
            "sap" => "straightairpipe 0.001 *".into(),
            "bp" => "brakepipe 0.001 *".into(),
            "er" => "equalizingreservoir 0.001 *".into(),
            "door" => "1 doors -".into(),
            "csc" => "constspeed".into(),
            "power" => "brakenotchlinear 0 powernotch ?".into(),
            "locobrake" | "locobrakenotch" => "locobrakenotch".into(),
            "brake" => "brakenotchlinear".into(),
            "rev" | "reverser" => "reversernotch ++".into(),
            "atc" => "271 pluginstate".into(),
            "horn" | "klaxon" | "primaryhorn" | "primaryklaxon" | "secondaryhorn"
            | "secondaryklaxon" | "doorbuttonl" | "doorbuttonr" | "wiperposition" | "wheelslip"
            | "sanders" | "sandlevel" | "routelimit" => s.into(),
            _ if s.starts_with("ats") => {
                format!("{} ats", s[3..].parse::<i32>().unwrap_or_default())
            }
            _ if s.starts_with("doorl") || s.starts_with("doorr") => {
                let i = s[5..].parse::<i32>().unwrap_or_default();
                if i64::from(i) >= c.cars as i64 {
                    return Ok("2".into());
                }
                format!(
                    "{} {}doorsindex ceiling",
                    i,
                    if s.starts_with("doorl") {
                        "left"
                    } else {
                        "right"
                    }
                )
            }
            _ => return Err(FormatError::Invalid(format!("unknown panel subject {s}"))),
        };
        Ok(match d {
            Some(n) => select_digit(&code, n),
            None => code,
        })
    }
    /// Compile after resolving the train consist and source texture width.
    /// The resulting program uses the same host and state as animated objects.
    pub fn program(&self, c: CabContext) -> Result<Program, FormatError> {
        if let Some(code) = &self.function {
            return Program::infix(code);
        }
        if let Some(code) = &self.legacy_rpn {
            return Program::rpn(code);
        }
        let [min, max] = self.range;
        let [first, last] = self.angles;
        let mut f = self.subject_code(c)?;
        match self.kind {
            Timetable => f = "panel2timetable".into(),
            PilotLamp => f.push_str(" 1 == --"),
            Needle | DigitalGauge => {
                if min == max {
                    return Err(FormatError::Invalid("panel gauge has zero range".into()));
                }
                if self.kind == DigitalGauge && self.step != 0. {
                    f += &format!(" {} * floor {} *", 1. / self.step, self.step);
                }
                let a = (last - first) / (max - min);
                let b = (first * max - last * min) / (max - min);
                f += &if self.kind == Needle {
                    format!(" {a} * {b} +")
                } else {
                    format!(" {a} {b} fma")
                };
            }
            LinearGauge => {
                if min >= max || (c.texture_width == 0 && self.size[0] != 0.) {
                    return Err(FormatError::Invalid(
                        "linear gauge range or texture width".into(),
                    ));
                }
                let ftc = if self.size[0] == 0. {
                    1.
                } else {
                    1. - self.size[0] / f64::from(c.texture_width)
                };
                f = format!(
                    "{f} {max} < {f} {min} > {f} {} - {} * 0 ? {ftc} ?",
                    min.max(0.),
                    ftc / (max - min)
                );
            }
            BrakeIndicator => {
                let pow = u32::from(c.power_notches);
                let max = pow + u32::from(c.brake_notches);
                let em = if c.air_brake {
                    pow + 3
                } else {
                    max + 1 + u32::from(c.hold_brake)
                };
                let hold = !c.air_brake && c.hold_brake;
                let offset = pow + u32::from(hold);
                f = format!("brakenotch 0 > brakenotch {offset} + {pow} powernotch - ?");
                if hold {
                    f = format!("holdbrake {offset} {f} ?");
                }
                f = format!("emergencybrake {em} {f} ?");
            }
            DigitalNumber | Atc => {}
        }
        Program::rpn(&f)
    }
}
