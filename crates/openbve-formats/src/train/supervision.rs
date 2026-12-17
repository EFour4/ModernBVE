//! Plugins/Train.OpenBve/Train/XML/TrainXmlParser.CarNode.cs:250-275.
use roxmltree::Node;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intervention {
    CutsPower,
    ApplyBrake,
    ApplyEmergencyBrake,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Power,
    Brake,
    AnyHandle,
    Independent,
    HeldKey,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisionTrigger {
    Always,
    TrainMoving,
    DirectionSet,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupervisionConfig {
    pub intervention: Intervention,
    pub reset: ResetMode,
    pub trigger: SupervisionTrigger,
    pub alert_time: f64,
    pub intervention_time: f64,
    pub required_stop: f64,
    pub loop_alert: bool,
    pub loop_alarm: bool,
}
impl SupervisionConfig {
    pub fn parse(car: Node<'_, '_>) -> Option<Self> {
        let block = car.children().find(|node| {
            node.tag_name()
                .name()
                .eq_ignore_ascii_case("DriverSupervisionDevice")
        })?;
        let text = |name: &str| {
            block
                .children()
                .find(|n| n.tag_name().name().eq_ignore_ascii_case(name))
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
        };
        let time = |name: &str| {
            text(name)
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .unwrap_or_default()
        };
        let intervention = match text("Type").as_str() {
            "cutspower" | "1" => Intervention::CutsPower,
            "applybrake" | "2" => Intervention::ApplyBrake,
            "applyemergencybrake" | "3" => Intervention::ApplyEmergencyBrake,
            _ => return None,
        };
        let reset = match text("Mode").as_str() {
            "brake" | "1" => ResetMode::Brake,
            "anyhandle" | "2" => ResetMode::AnyHandle,
            "independant" | "independent" | "3" => ResetMode::Independent,
            "heldkey" | "4" => ResetMode::HeldKey,
            _ => ResetMode::Power,
        };
        let trigger = match text("TriggerMode").as_str() {
            "trainmoving" | "1" => SupervisionTrigger::TrainMoving,
            "directionset" | "2" => SupervisionTrigger::DirectionSet,
            _ => SupervisionTrigger::Always,
        };
        let alert = time("AlarmTime");
        let intervention_time = time("InterventionTime");
        Some(Self {
            intervention,
            reset,
            trigger,
            alert_time: if alert == 0. {
                intervention_time
            } else {
                alert
            },
            intervention_time,
            required_stop: time("RequiredStopTime"),
            loop_alert: matches!(text("LoopingAlert").as_str(), "1" | "true"),
            loop_alarm: matches!(text("LoopingAlarm").as_str(), "1" | "true"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn driver_device_enums_alarm_time_and_disabled_default() -> Result<(), roxmltree::Error> {
        let doc = roxmltree::Document::parse(
            "<Train><Car><DriverSupervisionDevice><Type>ApplyEmergencyBrake</Type><Mode>Independant</Mode><TriggerMode>DirectionSet</TriggerMode><InterventionTime>12.5</InterventionTime><LoopingAlarm>true</LoopingAlarm></DriverSupervisionDevice></Car><Car/></Train>",
        )?;
        let mut configs = doc
            .root_element()
            .children()
            .filter_map(SupervisionConfig::parse);
        assert_eq!(
            configs.next(),
            Some(SupervisionConfig {
                intervention: Intervention::ApplyEmergencyBrake,
                reset: ResetMode::Independent,
                trigger: SupervisionTrigger::DirectionSet,
                alert_time: 12.5,
                intervention_time: 12.5,
                required_stop: 0.,
                loop_alarm: true,
                loop_alert: false
            })
        );
        assert_eq!(configs.next(), None);
        Ok(())
    }
}
