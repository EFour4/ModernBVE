//! Little-endian u32 length (excluding itself), u32 sequence and byte opcode
//! or status. Payload uses i32 for booleans and enums, f64 for physical units.
//! Keep in sync with worker/. Never allocate based on unvalidated plugin counts.
use super::{Event, Frame, Handles, HostError, Output, Response, VehicleSpecs};
use std::io::{Read, Write};

const MAX_BYTES: usize = 1024 * 1024;
const HEADER: usize = 5;

pub(crate) enum Request {
    Load,
    Specs(VehicleSpecs),
    Event(Event),
    Elapse(Frame),
    Unload,
}

pub(crate) fn exchange(
    input: &mut impl Write,
    output: &mut impl Read,
    sequence: u32,
    request: Request,
) -> Response {
    let elapse = matches!(request, Request::Elapse(_));
    let mut bytes = sequence.to_le_bytes().to_vec();
    encode(&mut bytes, request)?;
    input.write_all(&(bytes.len() as u32).to_le_bytes())?;
    input.write_all(&bytes)?;
    input.flush()?;

    let size = u32::from_le_bytes(read_word(output)?) as usize;
    if !(HEADER..=MAX_BYTES).contains(&size) {
        return Err(HostError::Protocol("invalid frame size"));
    }
    bytes.resize(size, 0);
    output.read_exact(&mut bytes)?;
    let mut payload = bytes.as_slice();
    if u32::from_le_bytes(read_word(&mut payload)?) != sequence {
        return Err(HostError::Protocol("request sequence mismatch"));
    }
    match payload {
        [0, body @ ..] if elapse => decode_output(body).map(Some),
        [0] => Ok(None),
        [1, message @ ..] => Err(HostError::Plugin(
            String::from_utf8_lossy(message).into_owned(),
        )),
        _ => Err(HostError::Protocol("invalid acknowledgement")),
    }
}

fn encode(bytes: &mut Vec<u8>, request: Request) -> Result<(), HostError> {
    match request {
        Request::Load => bytes.push(0),
        Request::Specs(s) => fields(
            bytes,
            1,
            &[
                s.power_notches,
                s.brake_type as i32,
                s.brake_notches,
                s.hold_brake.into(),
                s.loco_brake.into(),
                s.cars,
                s.headlight_states,
            ],
        ),
        Request::Event(event) => match event {
            Event::Sections(sections) => {
                bytes.push(15);
                for s in sections {
                    let count = s.aspects.len();
                    if count == 0
                        || count > MAX_BYTES / 12
                        || bytes.len() + 16 + 12 * count > MAX_BYTES
                    {
                        return Err(HostError::Protocol("invalid route section size"));
                    }
                    bytes.extend(s.position.to_le_bytes());
                    bytes.extend(
                        (2 * i32::from(!s.value_based) + i32::from(s.permissive)).to_le_bytes(),
                    );
                    bytes.extend((count as u32).to_le_bytes());
                    for (number, limit) in s.aspects {
                        bytes.extend(number.to_le_bytes());
                        bytes.extend(limit.to_le_bytes());
                    }
                }
            }
            Event::SectionState(values) => {
                if values.len() > (MAX_BYTES - HEADER) / 4 {
                    return Err(HostError::Protocol("too many section states"));
                }
                fields(bytes, 16, &values);
            }
            Event::Stations(stations) => {
                const RECORD: usize = 4 + 7 * 8 + 5 * 4;
                if stations.len() > (MAX_BYTES - HEADER - 4) / RECORD {
                    return Err(HostError::Protocol("too many stations"));
                }
                fields(bytes, 14, &[stations.len() as i32]);
                for s in stations {
                    if s.name.len() > MAX_BYTES.saturating_sub(bytes.len() + RECORD)
                        || bytes.len() + RECORD > MAX_BYTES
                    {
                        return Err(HostError::Protocol("station frame too large"));
                    }
                    bytes.extend((s.name.len() as i32).to_le_bytes());
                    bytes.extend(s.name.as_bytes());
                    for v in [
                        s.arrival,
                        s.departure,
                        s.dwell,
                        s.position,
                        s.stop,
                        s.forward,
                        s.backward,
                    ] {
                        bytes.extend(v.to_le_bytes());
                    }
                    for v in [
                        i32::from(s.force_stop),
                        i32::from(s.left),
                        i32::from(s.right),
                        s.stop_mode,
                        s.kind,
                    ] {
                        bytes.extend(v.to_le_bytes());
                    }
                }
            }
            Event::Initialize(mode) => fields(bytes, 2, &[mode as i32]),
            Event::SetPower(n) => fields(bytes, 3, &[n]),
            Event::SetBrake(n) => fields(bytes, 4, &[n]),
            Event::SetReverser(n) => fields(bytes, 5, &[n]),
            Event::KeyDown(k) => fields(bytes, 6, &[k]),
            Event::KeyUp(k) => fields(bytes, 7, &[k]),
            Event::HornBlow(h) => fields(bytes, 8, &[h as i32]),
            Event::DoorChange(old, new) => fields(bytes, 9, &[old as i32, new as i32]),
            Event::SetSignal(signals) => {
                if signals.is_empty() || signals.len() > (MAX_BYTES - HEADER - 4) / 12 {
                    return Err(HostError::Protocol("invalid signal count"));
                }
                fields(bytes, 10, &[signals.len() as i32]);
                for signal in signals {
                    bytes.extend(signal.aspect.to_le_bytes());
                    bytes.extend(signal.distance.to_le_bytes());
                }
            }
            Event::SetBeaconData {
                kind,
                optional,
                signal,
            } => {
                fields(bytes, 11, &[kind, optional, signal.aspect]);
                bytes.extend(signal.distance.to_le_bytes());
            }
        },
        Request::Elapse(f) => {
            bytes.push(12);
            for value in [
                f.location,
                f.speed_mps,
                f.bc,
                f.mr,
                f.er,
                f.bp,
                f.sap,
                f.radius,
                f.cant,
                f.pitch,
                f.total_seconds,
                f.elapsed_seconds,
            ] {
                bytes.extend(value.to_le_bytes());
            }
            // Plugin.cs uses the maximum finite double for an empty line.
            bytes.extend(f.preceding.map_or(f64::MAX, |v| v.rear).to_le_bytes());
            bytes.extend(f.preceding.map_or(0., |v| v.speed_mps).to_le_bytes());
            bytes.extend((f.interlock as i32).to_le_bytes());
            let h = f.handles;
            for value in [
                h.reverser,
                h.power,
                h.brake,
                h.loco_brake,
                h.const_speed.into(),
                h.hold_brake.into(),
            ] {
                bytes.extend(value.to_le_bytes());
            }
        }
        Request::Unload => bytes.push(13),
    }
    Ok(())
}

fn fields(bytes: &mut Vec<u8>, opcode: u8, fields: &[i32]) {
    bytes.push(opcode);
    for value in fields {
        bytes.extend(value.to_le_bytes());
    }
}

fn read_word(reader: &mut impl Read) -> std::io::Result<[u8; 4]> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn decode_output(mut bytes: &[u8]) -> Result<Output, HostError> {
    fn int(bytes: &mut &[u8]) -> Result<i32, HostError> {
        Ok(i32::from_le_bytes(read_word(bytes)?))
    }
    fn boolean(bytes: &mut &[u8]) -> Result<bool, HostError> {
        match int(bytes)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(HostError::Protocol("invalid boolean")),
        }
    }
    let handles = Handles {
        reverser: int(&mut bytes)?,
        power: int(&mut bytes)?,
        brake: int(&mut bytes)?,
        loco_brake: int(&mut bytes)?,
        const_speed: boolean(&mut bytes)?,
        hold_brake: boolean(&mut bytes)?,
    };
    let count = int(&mut bytes)? as usize;
    let mut sound = [0; 256];
    // Older workers end immediately after sound[255].
    if count > MAX_BYTES / 4 || bytes.len() < (count + sound.len()) * 4 {
        return Err(HostError::Protocol("invalid panel size"));
    }
    let mut panel = Vec::with_capacity(count);
    for _ in 0..count {
        panel.push(int(&mut bytes)?);
    }
    for sample in &mut sound {
        *sample = int(&mut bytes)?;
    }
    let mut wayside = Vec::new();
    if bytes.len() > 2 {
        let (records, tail) = bytes[2..].as_chunks::<8>();
        if !tail.is_empty() {
            return Err(HostError::Protocol("truncated wayside update"));
        }
        for record in records {
            let mut record = &record[..];
            wayside.push((
                int(&mut record)?
                    .try_into()
                    .map_err(|_| HostError::Protocol("negative section"))?,
                int(&mut record)?,
            ));
        }
        bytes = &bytes[..2];
    }
    use super::DoorInterlock;
    let interlock = if let [flag, state] = bytes {
        let state = *state;
        bytes = std::slice::from_ref(flag);
        match state {
            0 => DoorInterlock::Unlocked,
            1 => DoorInterlock::Left,
            2 => DoorInterlock::Right,
            3 => DoorInterlock::Locked,
            _ => return Err(HostError::Protocol("invalid door interlock")),
        }
    } else {
        DoorInterlock::Unlocked
    };
    Ok(Output {
        wayside,
        interlock,
        disable_time_acceleration: match bytes {
            [] | [0] => false,
            [1] => true,
            _ => return Err(HostError::Protocol("invalid time acceleration flag")),
        },
        handles,
        panel,
        sound,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(bytes: &[u8]) -> Response {
        exchange(&mut Vec::new(), &mut &bytes[..], 7, Request::Load)
    }

    #[test]
    fn reject_unbounded_frames_and_wrong_sequence() {
        assert!(matches!(
            reply(&u32::MAX.to_le_bytes()),
            Err(HostError::Protocol(_))
        ));
        assert!(matches!(
            reply(&[5, 0, 0, 0, 6, 0, 0, 0, 0]),
            Err(HostError::Protocol(_))
        ));
        assert!(matches!(
            reply(&[6, 0, 0, 0, 7, 0, 0, 0, 0, 0]),
            Err(HostError::Protocol(_))
        ));
    }

    #[test]
    fn propagate_worker_diagnostic() {
        let failure = reply(&[8, 0, 0, 0, 7, 0, 0, 0, 1, b'b', b'a', b'd']);
        assert!(matches!(failure, Err(HostError::Plugin(msg)) if msg == "bad"));
    }

    #[test]
    fn signals_include_the_upcoming_section_and_full_precision_distance() -> Result<(), HostError> {
        use crate::Signal;
        let mut bytes = Vec::new();
        let signals = vec![
            Signal {
                aspect: 3,
                distance: -12.5,
            },
            Signal {
                aspect: 0,
                distance: f64::MAX,
            },
        ];
        encode(&mut bytes, Request::Event(Event::SetSignal(signals)))?;
        assert_eq!(bytes.len(), 29);
        assert_eq!(bytes[..9], [10, 2, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(bytes[9..17], (-12.5f64).to_le_bytes());
        assert_eq!(bytes[17..21], [0; 4]);
        assert_eq!(bytes[21..], f64::MAX.to_le_bytes());
        Ok(())
    }

    #[test]
    fn reject_missing_signal_before_calling_worker() {
        let mut input = Vec::new();
        let event = Event::SetSignal(Vec::new());
        let result = exchange(&mut input, &mut std::io::empty(), 1, Request::Event(event));
        assert!(matches!(result, Err(HostError::Protocol(_))));
        assert!(input.is_empty());
    }

    #[test]
    fn plugin_can_inhibit_time_acceleration_without_changing_legacy_panel_layout()
    -> Result<(), HostError> {
        let mut bytes = vec![0; 28 + 256 * 4];
        assert!(!decode_output(&bytes)?.disable_time_acceleration);
        bytes.push(1);
        assert!(decode_output(&bytes)?.disable_time_acceleration);
        bytes.extend(0i32.to_le_bytes());
        assert!(decode_output(&bytes).is_err());
        Ok(())
    }

    #[test]
    fn aspect_changes_follow_the_interlock_and_reject_partial_records() -> Result<(), HostError> {
        let mut bytes = vec![0; 28 + 256 * 4 + 2];
        bytes.extend(7u32.to_le_bytes());
        bytes.extend(4i32.to_le_bytes());
        assert_eq!(decode_output(&bytes)?.wayside, [(7, 4)]);
        bytes.pop();
        assert!(decode_output(&bytes).is_err());
        Ok(())
    }
    #[test]
    fn reject_panel_count_before_allocating() {
        let mut bytes = vec![0; 24];
        bytes.extend(i32::MAX.to_le_bytes());
        assert!(matches!(decode_output(&bytes), Err(HostError::Protocol(_))));
    }
}
