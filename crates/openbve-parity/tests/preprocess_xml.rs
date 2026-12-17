//! Route.CsvRw/XML/StationXml.cs and XML/MarkerScript.cs
use openbve_formats::{FormatError, route::*};
use std::path::Path;
fn parse(raw: &str) -> Result<Route, FormatError> {
    parse_route(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/preprocess/main.csv"),
        raw,
        42,
    )
}
#[test]
fn request_stop_defaults_and_absolute_lookahead() -> Result<(), FormatError> {
    let r = parse(
        "With Track,0,.Sta First;;;;;;;;;;;2,5,.Stop 0,100,.StationXML station.xml,105,.Stop 1,200,.Sta Last",
    )?;
    let s = &r.stations[1];
    assert_eq!(s.name, "Request & Go");
    assert_eq!(s.kind, StationType::Request);
    assert_eq!(s.stop_mode, StopMode::PlayerRequest);
    assert_eq!(s.arrival, Some(33630.));
    assert_eq!(s.doors, Side::Right);
    assert!(s.force_stop && s.pass_alarm);
    assert_eq!(s.system, SafetySystem::Atc);
    assert_eq!((s.dwell, s.passenger_ratio, s.reopen), (15., 1.5, 0.25));
    assert_eq!(s.timetable, Some(2));
    assert!(s.departure_sound.ends_with("bell.wav"));
    assert_eq!(s.departure_radius, 72.);
    let request = s
        .request
        .as_ref()
        .ok_or_else(|| FormatError::Invalid("request missing".into()))?;
    assert_eq!(request.position.0, 20.);
    assert_eq!(request.probabilities, [90, 75, 35]);
    assert_eq!(request.early, Some(33540.));
    assert!(request.full_speed);
    assert_eq!(request.max_cars, 8);
    assert_eq!(request.stop_messages, ["Brake"; 3]);
    assert_eq!(request.pass_messages, ["Fast", "Go", ""]);
    Ok(())
}
#[test]
fn marker_variants_and_negative_xml_distance() -> Result<(), FormatError> {
    let r = parse("With Track,0,.Pitch 0,50,.Marker marker.xml,90,.Marker image.xml,120")?;
    let m = &r.markers[0];
    assert_eq!((m.start, m.end), (50., 86.));
    assert_eq!(m.text, "Ready");
    assert_eq!(m.color, "green");
    let script = m
        .script
        .as_ref()
        .ok_or_else(|| FormatError::Invalid("script missing".into()))?;
    assert_eq!(script.trains, ["Express", "Local"]);
    assert_eq!(script.timeout, Some(5.));
    assert_eq!(
        script.early.as_ref().map(|e| (e.time, e.color.as_str())),
        Some((36900., "red"))
    );
    assert_eq!(script.late.as_ref().map(|e| e.text.as_str()), Some("Go"));
    let image = &r.markers[1];
    // C# assigns EndingPosition = StartingPosition before subtracting.
    assert_eq!((image.start, image.end), (0., 90.));
    assert!(image.image && image.text.ends_with("arrow.png"));
    assert_eq!(image.script.as_ref().and_then(|v| v.size), Some([64., 32.]));
    Ok(())
}
