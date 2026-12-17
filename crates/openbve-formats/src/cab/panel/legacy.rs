//! Train.OpenBve/Panel/PanelCfgParser.cs and localized PanelKey/PanelSubject.
use super::*;
fn pressure_subject(s: &str) -> Option<&'static str> {
    Some(match s.trim().to_ascii_lowercase().as_str() {
        "bc" | "1" | "ブレーキシリンダ" => "brakecylinder",
        "sap" | "2" | "直通管" => "straightairpipe",
        "bp" | "3" | "ブレーキ管" | "制動管" => "brakepipe",
        "er"
        | "4"
        | "釣り合い空気溜め"
        | "釣り合い空気ダメ"
        | "つりあい空気溜め"
        | "ツリアイ空気ダメ" => "equalizingreservoir",
        "mr" | "5" | "元空気溜め" | "元空気ダメ" => "mainreservoir",
        _ => return None,
    })
}
fn gauge(b: &Block) -> Element {
    let mut e = Element::new(
        b,
        if b.num("type", 0.) == 1. {
            DigitalGauge
        } else {
            Needle
        },
    );
    e.location = b.vector("center").unwrap_or_default();
    e.background = b.text("background");
    e.cover = b.text("cover");
    e.layer = 5;
    e
}
fn sweep(e: &mut Element, angle: f64, variable: &str) {
    let [min, max] = e.range;
    let a = 2. * (PI - angle) / (max - min);
    let offset = if e.kind == Needle { PI } else { 0. };
    let b = angle - TAU * min / (max - min) + offset;
    e.angles = if e.kind == Needle {
        [angle + PI, 3. * PI - angle]
    } else {
        [angle - TAU, TAU - angle]
    };
    e.legacy_rpn = Some(format!("{variable} {a} {b} fma"));
}
impl Element {
    /// ATC indications use discrete speed labels and a separate unlit state.
    pub fn atc_location(&self, frame: usize) -> Option<[f64; 2]> {
        if self.kind != Atc {
            return None;
        }
        let speed = [0., 15., 25., 45., 55., 65., 75., 90., 100., 110., 120.];
        let a = frame
            .checked_sub(1)
            .and_then(|i| speed.get(i))
            .map_or(PI, |s| {
                self.angles[0]
                    + (self.angles[1] - self.angles[0]) * s * 0.277777777777778 / self.range[1]
            });
        Some([
            self.location[0] + a.sin() * self.radius,
            self.location[1] - a.cos() * self.radius,
        ])
    }
}
pub fn parse_panel(source: &str) -> Panel {
    let mut p = Panel::new(source);
    p.resolution = 480.;
    p.bounds = [0., 0., 480., 440.];
    p.center = [240., 220.];
    p.legacy_top = 240.;
    p.day = Some("panel.bmp".into());
    let mut view = [0.; 2];
    for b in &p.blocks {
        b.warn_unknown(
            &mut p.warnings,
            "background yaw pitch type needle lowerneedle upperneedle
            center radius cover unit maximum minimum angle atc atcradius number corner size turnon
            turnoff image width",
        );
        let corner = b.vector("corner").unwrap_or_default();
        let unit = b.val("unit").unwrap_or_default().to_ascii_lowercase();
        match b.section.as_str() {
            "panel" => {
                if let Some(name) = b.text("background") {
                    p.day = Some(name);
                }
            }
            "view" => {
                if let Some(v) = b.val("yaw").and_then(number) {
                    view[0] = v.atan();
                }
                if let Some(v) = b.val("pitch").and_then(number) {
                    view[1] = v.atan() - 0.191986217719376;
                }
            }
            "pressuregauge" | "pressuremeter" | "pressureindicator" | "圧力計" => {
                let factor = match unit.as_str() {
                    "1" | "kgf/cm2" | "kgf/cm^2" | "kg/cm2" | "kg/cm^2" => 98066.5,
                    _ => 1000.,
                };
                for (key, side, layer) in [("lowerneedle", "lower", 4), ("upperneedle", "upper", 5)]
                {
                    let mut e = gauge(b);
                    if layer == 4 && e.kind == DigitalGauge {
                        continue;
                    }
                    let Some(value) = b.val(key) else {
                        continue;
                    };
                    let (subject, color) = value.split_once(':').unwrap_or((value, ""));
                    let Some(var) = pressure_subject(subject) else {
                        p.warnings.push(format!(
                            "line {}: invalid pressure subject {subject}",
                            b.line
                        ));
                        continue;
                    };
                    e.color = rgb(color).unwrap_or_default();
                    e.layer = layer;
                    if e.kind == Needle {
                        e.day = Some(format!("needle_pressuregauge_{side}.png"));
                    }
                    e.range = [e.range[0] * factor, e.range[1] * factor];
                    if e.range[0] == e.range[1] {
                        p.warnings
                            .push(format!("line {}: empty pressure range", b.line));
                        continue;
                    }
                    sweep(&mut e, b.num("angle", 45.).to_radians(), var);
                    p.elements.push(e);
                }
            }
            "speedometer" | "speedindicator" | "速度計" => {
                let mut e = gauge(b);
                e.range = [
                    0.,
                    b.val("maximum")
                        .and_then(number)
                        .map_or(33.3333333333333, |v| v * 0.277777777777778),
                ];
                if e.range[1] == 0. {
                    p.warnings
                        .push(format!("line {}: zero maximum speed", b.line));
                    continue;
                }
                e.color = b.color("needle", if e.kind == Needle { [255; 3] } else { [0; 3] });
                let angle = b.num("angle", 60.).to_radians();
                if let Some(atc) = b.text("atc") {
                    let mut a = Element::new(b, Atc);
                    a.day = Some(atc);
                    a.location = e.location;
                    a.radius = b.num("atcradius", 0.);
                    a.layer = 4;
                    a.angles = [angle + PI, 3. * PI - angle];
                    a.range = e.range;
                    a.legacy_rpn = Some("271 pluginstate".into());
                    p.elements.push(a);
                }
                if e.kind == Needle {
                    e.day = Some("needle_speedometer.png".into());
                }
                sweep(&mut e, angle, "speedometer abs");
                p.elements.push(e);
            }
            "digitalindicator" | "デジタル速度計" => {
                let size = b.vector("size").unwrap_or_default();
                if size.iter().any(|s| *s < 1.) || b.val("number").is_none() {
                    p.warnings
                        .push(format!("line {}: invalid digit strip", b.line));
                    continue;
                }
                let factor = match unit.as_str() {
                    "mph" | "1" => 2.2369362920544,
                    "m/s" | "2" => 1.,
                    _ => 3.6,
                };
                for i in 0..3 {
                    let mut e = Element::new(b, DigitalNumber);
                    e.size = size;
                    e.day = b.text("number");
                    e.location = [corner[0] + f64::from(i) * size[0], corner[1]];
                    e.layer = 7;
                    e.legacy_rpn = Some(subjects::select_digit(
                        &format!("speedometer abs {factor} *"),
                        2 - i,
                    ));
                    p.elements.push(e);
                }
            }
            "pilotlamp" | "知らせ灯" => {
                let mut e = Element::new(b, PilotLamp);
                e.location = corner;
                e.day = b.text("turnon");
                e.off = b.text("turnoff");
                e.layer = 2;
                if e.day.is_none() || e.off.is_none() {
                    p.warnings
                        .push(format!("line {}: missing lamp image", b.line));
                    continue;
                }
                e.legacy_rpn = Some("doors 0 !=".into());
                p.elements.push(e);
            }
            "watch" | "時計" => {
                for (name, layer, code) in [
                    (
                        "hour",
                        4,
                        "time 0.000277777777777778 * floor 0.523598775598298 *",
                    ),
                    (
                        "minute",
                        5,
                        "time 0.0166666666666667 * floor 0.10471975511966 *",
                    ),
                    ("second", 6, "time floor 0.10471975511966 *"),
                ] {
                    let mut e = Element::new(b, Needle);
                    e.day = Some(format!("needle_{name}.png"));
                    e.background = b.text("background");
                    e.location = b.vector("center").unwrap_or_default();
                    e.color = b.color("needle", [0; 3]);
                    e.radius = b.num("radius", 16.);
                    e.layer = layer;
                    e.damping = Damping::new(20., 0.4).ok();
                    e.legacy_rpn = Some(code.into());
                    p.elements.push(e);
                }
            }
            "brakeindicator" | "ハンドルの段表示" => {
                let mut e = Element::new(b, BrakeIndicator);
                e.day = b.text("image");
                e.layer = 1;
                e.location = corner;
                e.size[0] = e.size[0].round_ties_even().max(1.);
                if e.day.is_some() {
                    p.elements.push(e);
                } else {
                    p.warnings
                        .push(format!("line {}: missing brake indicator image", b.line));
                }
            }
            _ => p
                .warnings
                .push(format!("line {}: unknown section {}", b.line, b.section)),
        }
    }
    p.legacy_angles = Some(view);
    p
}
