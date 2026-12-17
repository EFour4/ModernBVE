//! OpenBVE System/Input/ProcessControls.Digital.cs and GameWindow.UpdateMessages.
//! Message lifetimes use real seconds, independent of the simulation factor.
use super::{Language, State, messages::Kind};
use crate::Camera;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    #[default]
    Normal,
    Debug,
    Hidden,
}

pub(super) struct Notice {
    pub kind: Kind,
    pub expires: f64,
    key: &'static str,
    fallback: &'static str,
    suffix: String,
}

impl Notice {
    pub fn text(&self, language: &Language) -> String {
        let base = language.get(self.key).unwrap_or(self.fallback);
        format!("{base}{}", self.suffix)
    }
}

impl State {
    pub fn uncouple_notice(
        &mut self,
        car: usize,
        end: openbve_sim::CouplerEnd,
        result: Option<Result<(), openbve_sim::UncoupleError>>,
    ) {
        use openbve_sim::{CouplerEnd, UncoupleError};
        let text = match result {
            None => (
                "notification.switchexterior_uncouple",
                "Switch to exterior view to uncouple.",
            ),
            Some(Err(UncoupleError::EndOfTrain)) => {
                ("notification.unable_uncouple", "Unable to uncouple here.")
            }
            Some(Err(UncoupleError::Fixed)) => {
                ("notification.fixed_uncouple", "This coupler is fixed.")
            }
            Some(Ok(())) => match end {
                CouplerEnd::Front => (
                    "notification.exterior_uncouplefront",
                    "Uncoupled in front of car",
                ),
                CouplerEnd::Rear => ("notification.exterior_uncouplerear", "Uncoupled behind car"),
            },
        };
        let suffix = if matches!(result, Some(Ok(()))) {
            format!(" {}", car + 1)
        } else {
            String::new()
        };
        self.post(Kind::Uncouple, 5., text, suffix);
    }

    fn post(
        &mut self,
        kind: Kind,
        seconds: f64,
        (key, fallback): (&'static str, &'static str),
        suffix: String,
    ) {
        self.notifications
            .retain(|n| n.kind != kind && n.expires > self.elapsed);
        self.notifications.push(Notice {
            kind,
            expires: self.elapsed + seconds,
            key,
            fallback,
            suffix,
        });
    }

    pub fn reset_notices(&mut self) {
        self.notifications.clear();
        self.readout.reset();
    }

    pub fn toggle_interface(&mut self) {
        if self.ats_debug {
            self.ats_debug = false;
            return;
        }
        self.interface = match self.interface {
            Interface::Normal if !self.expert => Interface::Debug,
            Interface::Normal | Interface::Debug => Interface::Hidden,
            Interface::Hidden => Interface::Normal,
        };
    }

    pub fn restricted_in_expert(&mut self) -> bool {
        if self.expert {
            self.post(
                Kind::Expert,
                5.,
                (
                    "notification.notavailableexpert",
                    "This feature is not available in Expert mode.",
                ),
                String::new(),
            );
        }
        self.expert
    }
    pub fn toggle_fast(&mut self, factor: f64, inhibited: bool) {
        if inhibited || self.restricted_in_expert() {
            return;
        }
        self.fast = !self.fast && factor > 1.;
        let speed = if self.fast { factor } else { 1. };
        self.post(Kind::Time, 5., ("", ""), format!("{speed}x"));
    }
    pub fn camera_notice(
        &mut self,
        camera: Camera,
        car: usize,
        lookahead: bool,
        fly: bool,
        zoom: bool,
    ) {
        let key = match camera {
            Camera::Cab if lookahead => (
                "notification.interior_lookahead",
                "Interior camera (look ahead)",
            ),
            Camera::Cab => ("notification.interior", "Interior camera"),
            Camera::Exterior => ("notification.exterior", "Exterior camera"),
            Camera::Track if fly && zoom => {
                ("notification.flybyzooming", "Fly-by camera (zooming)")
            }
            Camera::Track if fly => ("notification.flybynormal", "Fly-by camera (normal)"),
            Camera::Track => ("notification.track", "Track camera"),
        };
        let suffix = if camera == Camera::Exterior {
            format!(" {}", car + 1)
        } else {
            String::new()
        };
        self.post(Kind::Camera, 2., key, suffix);
    }
    pub fn mouse_grab(&mut self, on: bool) {
        let key = if on {
            ("notification.mousegrab_on", "Mouse grab: on")
        } else {
            ("notification.mousegrab_off", "Mouse grab: off")
        };
        self.post(Kind::Mouse, 2., key, String::new());
    }
    pub fn cpu(&mut self, low: bool) {
        let key = if low {
            ("notification.cpu_low", "CPU: low")
        } else {
            ("notification.cpu_normal", "CPU: normal")
        };
        self.post(Kind::Cpu, 2., key, String::new());
    }
    pub fn restriction(&mut self, on: bool) {
        let key = if on {
            (
                "notification.camerarestriction_on",
                "Camera restriction: on",
            )
        } else {
            (
                "notification.camerarestriction_off",
                "Camera restriction: off",
            )
        };
        self.post(Kind::Restriction, 2., key, String::new());
    }
    pub fn toggle_backface(&mut self) {
        self.no_culling ^= true;
        let key = if self.no_culling {
            ("notification.backfaceculling_off", "Backface culling: off")
        } else {
            ("notification.backfaceculling_on", "Backface culling: on")
        };
        self.post(Kind::Backface, 2., key, String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn camera_and_real_time_acceleration_are_independent() -> anyhow::Result<()> {
        let english = Language::read(&crate::ui::asset().join("Languages/en-US.xlf"))?;
        let mut s = State::default();
        assert!(!s.clock);
        s.toggle_fast(5., true);
        assert!(!s.fast && s.notifications.is_empty());
        s.toggle_fast(5., false);
        assert_eq!(s.notifications[0].text(&english), "5x");
        s.elapsed = 1.;
        s.camera_notice(Camera::Exterior, 2, false, false, false);
        assert_eq!(s.notifications[0].expires, 5.);
        assert_eq!(s.notifications[1].text(&english), "Exterior camera 3");
        assert_eq!(s.notifications[1].expires, 3.);
        s.toggle_fast(5., false);
        assert_eq!(s.notifications[1].text(&english), "1x");
        s.expert = true;
        s.toggle_fast(5., false);
        assert!(!s.fast);
        assert_eq!(
            s.notifications[2].text(&english),
            "This feature is not available in Expert mode."
        );
        Ok(())
    }
    #[test]
    fn interface_and_ats_overlay_have_separate_cycles() {
        let mut s = State::default();
        s.toggle_interface();
        assert_eq!(s.interface, Interface::Debug);
        s.ats_debug = true;
        s.toggle_interface();
        assert!(!s.ats_debug);
        assert_eq!(s.interface, Interface::Debug);
        s.toggle_interface();
        assert_eq!(s.interface, Interface::Hidden);
        s.toggle_interface();
        assert_eq!(s.interface, Interface::Normal);
        s.expert = true;
        s.toggle_interface();
        assert_eq!(s.interface, Interface::Hidden);
    }
}
