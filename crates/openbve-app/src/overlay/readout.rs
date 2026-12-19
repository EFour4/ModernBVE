//! CurrentRoute.NextSection/NextStation, TrainBase.Physics.cs:136 and
//! ProcessControls.Digital.cs:1029. Format with the selected XLIFF pack.
use super::{
    Language, Route,
    messages::{Kind, Messages},
};
use openbve_formats::route::Event;
use openbve_sim::World;

#[derive(Default)]
pub struct Readout {
    pub automatic: bool,
    signal: Option<usize>,
    station: Option<usize>,
    pending: Vec<Announcement>,
}

struct Announcement {
    kind: Kind,
    key: &'static str,
    fallback: &'static str,
    substitutions: Vec<(&'static str, String)>,
    until: f64,
}

impl Readout {
    pub fn new(cfg: &crate::Config) -> Self {
        Self {
            automatic: cfg
                .get("interface", "accessibility")
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            ..Self::default()
        }
    }
    pub fn reset(&mut self) {
        *self = Self {
            automatic: self.automatic,
            ..Self::default()
        };
    }
    fn put(
        &mut self,
        kind: Kind,
        now: f64,
        key: &'static str,
        fallback: &'static str,
        values: Vec<(&'static str, String)>,
    ) {
        self.pending.retain(|a| a.kind != kind && a.until > now);
        self.pending.push(Announcement {
            kind,
            key,
            fallback,
            substitutions: values,
            until: now + 10.,
        });
    }
    pub(super) fn update(&self, messages: &mut Messages, lang: &Language, now: f64) {
        for a in self.pending.iter().filter(|a| a.until > now) {
            let mut text = lang.get(a.key).unwrap_or(a.fallback).to_owned();
            for (key, value) in &a.substitutions {
                text = text.replace(key, value);
            }
            if a.key == "message.train_currentspeed" {
                text.push_str("km/h");
            }
            messages.put(a.kind, text, a.until - now);
        }
    }
    pub fn speed(&mut self, route: &Route, speed: f64, now: f64) {
        self.put(
            Kind::Access,
            now,
            "message.train_currentspeed",
            "Current speed is [speed]",
            vec![("[speed]", display_speed(route, speed.abs()))],
        );
    }
    pub fn signal(&mut self, route: &Route, world: &World<'_>, front: f64, now: f64, manual: bool) {
        let i = route.sections.partition_point(|s| s.position.0 <= front);
        let Some(s) = route.sections.get(i) else {
            return;
        };
        let d = s.position.0 - front;
        if !manual && (self.signal == Some(i) || d >= 500.) {
            return;
        }
        let mut values = vec![("[distance]", format!("{d:.1}m"))];
        if manual {
            let Some(signal) = world.signals().get(i) else {
                return;
            };
            values.push(("[aspect]", signal.aspect.to_string()));
            self.put(
                Kind::Signal,
                now,
                "message.route_nextsection_aspect",
                "Next signal in [distance], with aspect [aspect]",
                values,
            );
        } else {
            self.signal = Some(i);
            self.put(
                Kind::Signal,
                now,
                "message.route_nextsection",
                "Next signal in [distance]",
                values,
            );
        }
    }
    pub fn station(&mut self, route: &Route, front: f64, now: f64, manual: bool) {
        let i = route.stations.partition_point(|s| s.position.0 <= front);
        if i == 0 {
            return;
        }
        let Some(s) = route.stations.get(i) else {
            return;
        };
        let d = s.position.0 - front;
        if !manual && (self.station == Some(i) || d >= 500.) {
            return;
        }
        self.station = Some(i);
        self.put(
            Kind::Station,
            now,
            "message.route_nextstation",
            "Next station is [name] in [distance]",
            vec![
                ("[distance]", format!("{d:.1}m")),
                ("[name]", s.name.clone()),
            ],
        );
    }
    pub fn limits(&mut self, route: &Route, front: f64, rear: f64, now: f64) {
        let mut current = f64::INFINITY;
        let mut next = None;
        for event in &route.events {
            let Event::Limit { speed, rail, .. } = event.kind else {
                continue;
            };
            if rail.0 != 0 {
                continue;
            }
            let pos = event.position.0;
            if pos > front {
                if speed.is_finite() {
                    next = Some((speed, pos - front));
                }
                break;
            }
            current = if pos <= rear {
                speed
            } else {
                current.min(speed)
            };
        }
        let unit = route
            .settings
            .display_speed
            .as_ref()
            .map_or("km/h", |v| v.0.as_str());
        let number = |n: f64| format!("{n:.0}");
        self.put(
            Kind::Access,
            now,
            "message.route_nextlimit",
            "Current limit [limit] [unit]. Next [nextlimit] [limitunit] in [limitdistance] m",
            vec![
                (
                    "[limit]",
                    if current.is_finite() {
                        display_speed(route, current)
                    } else {
                        "unlimited".into()
                    },
                ),
                (
                    "[unit]",
                    if current.is_finite() {
                        unit.to_owned()
                    } else {
                        String::new()
                    },
                ),
                (
                    "[nextlimit]",
                    next.map_or("n/a".into(), |(v, _)| display_speed(route, v)),
                ),
                (
                    "[limitunit]",
                    if next.is_some() {
                        unit.to_owned()
                    } else {
                        String::new()
                    },
                ),
                (
                    "[limitdistance]",
                    next.map_or("n/a".into(), |(_, d)| number(d)),
                ),
            ],
        );
    }
    pub fn signaller(&mut self, route: &Route, world: &mut World<'_>, front: f64, now: f64) {
        let i = route.sections.partition_point(|s| s.position.0 <= front);
        self.pending
            .retain(|a| !matches!(a.kind, Kind::Access | Kind::Denied));
        if !route.sections.get(i).is_some_and(|s| s.permissive) {
            self.put(
                Kind::Access,
                now,
                "message.signal_access_invalid",
                "The next section is not a permissive section.",
                vec![],
            );
        } else if world.signals().get(i).is_none_or(|s| s.occupied) {
            self.put(
                Kind::Denied,
                now,
                "message.signal_access_denied",
                "Access denied.",
                vec![],
            );
        } else {
            world.grant_permission(i + 1);
            self.put(
                Kind::Access,
                now,
                "message.signal_access_granted",
                "Access granted.",
                vec![],
            );
        }
    }
}

fn display_speed(route: &Route, metres_per_second: f64) -> String {
    let kmh = (metres_per_second * 3.6).round_ties_even();
    let factor = route.settings.display_speed.as_ref().map_or(0., |v| v.1);
    if factor == 0. {
        kmh.to_string()
    } else {
        (kmh * factor).round_ties_even().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_units_convert_after_rounding_kmh() -> anyhow::Result<()> {
        let mut r = openbve_formats::route::parse_route(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/readout.csv"),
            "With Track\n0,.Section 0;4\n100",
            1,
        )?;
        r.settings.display_speed = Some(("mph".into(), 0.621371));
        assert_eq!(display_speed(&r, 20.), "45");
        Ok(())
    }

    #[test]
    fn approach_announces_once_and_manual_signal_adds_aspect() -> anyhow::Result<()> {
        let r = openbve_formats::route::parse_route(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/readout.csv"),
            "With Track\n0,.Section 0;4\n600,.SectionP 0;4\n700,.Section 0;4",
            1,
        )?;
        let mut w = World::new(&r);
        let mut a = Readout::default();
        a.signal(&r, &w, 100., 0., false);
        assert!(a.pending.is_empty());
        a.signal(&r, &w, 101., 1., false);
        a.signal(&r, &w, 102., 2., false);
        assert_eq!(a.pending[0].until, 11.);
        a.signal(&r, &w, 103., 3., true);
        assert_eq!(a.pending[0].substitutions[0].1, "497.0m");
        assert_eq!(a.pending[0].substitutions[1].0, "[aspect]");
        a.signaller(&r, &mut w, 103., 4.);
        assert!(w.signals()[1].permission);
        a.signaller(&r, &mut w, 603., 5.);
        assert_eq!(
            a.pending.last().map(|a| a.key),
            Some("message.signal_access_invalid")
        );
        Ok(())
    }
}
