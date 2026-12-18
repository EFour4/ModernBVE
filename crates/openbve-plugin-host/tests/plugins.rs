//! Exercise both ABI adapters through actual pipes, including x86 by-value structs.
#![cfg(windows)]

use openbve_plugin_host::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn fixtures() -> Result<&'static Path> {
    static BUILD: OnceLock<std::result::Result<PathBuf, String>> = OnceLock::new();
    let dir = BUILD
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"));
            let out = root
                .join("../../target")
                .join(format!("plugin tests {}", std::process::id()));
            let run = Command::new("powershell.exe")
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(root.join("worker/build.ps1"))
                .arg("-Output")
                .arg(&out)
                .arg("-Fixtures")
                .output()
                .map_err(|e| e.to_string())?;
            if !run.status.success() {
                return Err(format!(
                    "fixture build failed: {} {}",
                    String::from_utf8_lossy(&run.stdout),
                    String::from_utf8_lossy(&run.stderr)
                ));
            }
            Ok(out)
        })
        .as_ref()
        .map_err(String::as_str)?;
    Ok(dir)
}

fn load(plugin: &str) -> Result<PluginHost> {
    let dir = fixtures()?;
    let specs = VehicleSpecs {
        power_notches: 5,
        brake_type: BrakeType::ElectricCommand,
        brake_notches: 8,
        hold_brake: true,
        loco_brake: true,
        cars: 10,
        headlight_states: 3,
    };
    Ok(PluginHost::load(
        &dir.join("openbve-plugin-worker.exe"),
        &dir.join(plugin),
        specs,
        Initialization::OnService,
        Duration::from_secs(5),
    )?)
}

fn parity(plugin: &str) -> Result<()> {
    let mut host = load(plugin)?;
    // Wrap both bounded rings before checking callback order.
    host.send_all((0..70).map(Event::SetPower))?;
    host.send_all([
        Event::SetPower(4),
        Event::SetBrake(6),
        Event::SetReverser(-1),
        Event::KeyDown(3),
        Event::KeyUp(2),
        Event::HornBlow(Horn::Secondary),
        Event::DoorChange(Doors::None, Doors::Left),
        Event::DoorChange(Doors::Left, Doors::Both),
        Event::DoorChange(Doors::Both, Doors::None),
        Event::SetSignal(vec![
            Signal {
                aspect: 4,
                distance: 23.0,
            },
            Signal {
                aspect: 2,
                distance: 500.0,
            },
        ]),
        Event::SetBeaconData {
            kind: 17,
            optional: -123,
            signal: Signal {
                aspect: 5,
                distance: 123.5,
            },
        },
    ])?;
    let frame = Frame {
        preceding: None,
        interlock: DoorInterlock::Unlocked,
        location: 120043.25,
        speed_mps: 10.0,
        bc: 350000.0,
        mr: 740000.0,
        er: 430000.0,
        bp: 490000.0,
        sap: 230000.0,
        radius: 560.0,
        cant: 0.05,
        pitch: -1.0,
        total_seconds: 2073601.25,
        elapsed_seconds: 0.125,
        handles: Handles {
            reverser: -1,
            power: 4,
            brake: 6,
            loco_brake: 2,
            const_speed: false,
            hold_brake: true,
        },
    };
    let reply = host.elapse(frame)?;
    assert_eq!(reply.panel.len(), 256);
    // OpenBveApi/Runtime/Train/VehicleSpecs.cs, Win32PluginProxy.cs:138–145,
    // 221–276, 359–381. Time wraps every 24 days. Only door edges call Win32.
    assert_eq!(
        reply.panel[..25],
        [
            1, 8, 5, 2, 6, 10, -1, 4, 6, -1, 3, 2, 2, 1, 1, 4, 17, -123, 5, 123, 120043, 36, 1250,
            350000, 1
        ]
    );
    assert_eq!(
        reply.handles,
        Handles {
            power: 0,
            brake: 3,
            reverser: 1,
            const_speed: true,
            ..frame.handles
        }
    );
    assert_eq!(reply.sound[7], 1);
    host.send(Event::Initialize(Initialization::OffEmergency))?;
    let again = host.elapse(frame)?;
    assert_eq!(again.panel[6], 1);
    assert_eq!(again.panel[24], 2);
    assert_eq!(again.sound[7], 2);
    Ok(host.unload()?)
}

#[test]
fn worker_keeps_aslr_and_reports_pe32_preferred_and_actual_base() -> Result<()> {
    let dir = fixtures()?;
    let worker = dir.join("openbve-plugin-worker.exe");
    let pe = std::fs::read(&worker)?;
    let nt = u32::from_le_bytes(pe[60..64].try_into()?) as usize;
    let header = &pe[nt + 24..];
    assert_eq!(&pe[nt..nt + 6], b"PE\0\0\x4c\x01");
    assert_eq!(&header[28..32], &0x0040_0000_u32.to_le_bytes());
    assert_ne!(header[70] & 0x40, 0, "DYNAMIC_BASE");
    let mut process = Command::new(worker)
        .arg(dir.join("Native.dll"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // One Load frame followed by EOF. Do not assume where ASLR maps the fixture.
    process
        .stdin
        .take()
        .ok_or("stdin")?
        .write_all(&[5, 0, 0, 0, 0, 0, 0, 0, 0])?;
    let response = process.wait_with_output()?;
    assert_eq!(response.stdout, [5, 0, 0, 0, 0, 0, 0, 0, 0]);
    let message = String::from_utf8(response.stderr)?;
    assert!(
        message.contains("Native.dll preferred=0x6C900000 actual=0x"),
        "{message}"
    );
    Ok(())
}

#[test]
fn win32_ats_callbacks_from_64_bit_process() -> Result<()> {
    parity("Native.dll")
}

#[test]
fn successful_native_session_unloads_without_dispose() -> Result<()> {
    let mut host = load("Native.dll")?;
    host.send(Event::KeyDown(97))?;
    Ok(host.unload()?)
}

#[test]
fn repeated_native_reload_reaps_blocked_detach() -> Result<()> {
    for key in [98, 97, 98, 97] {
        let mut host = load("Native.dll")?;
        host.send(Event::KeyDown(key))?;
        let start = Instant::now();
        host.unload()?;
        assert!(start.elapsed() < Duration::from_secs(3));
    }
    Ok(())
}

#[test]
fn alternate_elve_export() -> Result<()> {
    parity("Elve.dll")
}

#[test]
fn managed_station_data_persists_across_reinitialization() -> Result<()> {
    let mut host = load("Managed.dll")?;
    host.send(Event::Stations(vec![Station {
        name: "羅湖".into(),
        stop: 4543.,
        right: true,
        departure: 38009.,
        ..Default::default()
    }]))?;
    host.send(Event::Initialize(Initialization::OnService))?;
    let data = host.elapse(Frame::default())?;
    assert_eq!(&data.panel[25..30], &[1, 2, 4543, 1, 38009]);
    Ok(host.unload()?)
}

#[test]
fn managed_preceding_and_door_interlock_round_trip() -> Result<()> {
    let mut host = load("Managed.dll")?;
    let response = host.elapse(Frame {
        location: 100.,
        preceding: Some(Preceding {
            rear: 225.,
            speed_mps: 10.,
        }),
        interlock: DoorInterlock::Left,
        ..Frame::default()
    })?;
    assert_eq!(&response.panel[30..34], &[225, 125, 36, 1]);
    assert_eq!(response.interlock, DoorInterlock::Locked);
    Ok(host.unload()?)
}

#[test]
fn managed_iruntime_callbacks() -> Result<()> {
    parity("Managed.dll")
}

#[test]
fn reference_openbve_ats_preserves_extended_panel_and_clock() -> Result<()> {
    // Plugins/OpenBveAts/Plugin.cs:45–65 and Train.cs:217–235. Compile the
    // unmodified reference plugin, including its train.dat fallback to ATS-Sx.
    let mut host = load("OpenBveAts.dll")?;
    for (total_seconds, clock) in [(3723.75, [1, 2, 3]), (86400.0, [0, 0, 0])] {
        let reply = host.elapse(Frame {
            total_seconds,
            elapsed_seconds: 0.01,
            ..Frame::default()
        })?;
        assert_eq!(reply.panel.len(), 272);
        assert_eq!(reply.panel[10..13], clock);
    }
    Ok(host.unload()?)
}

#[test]
fn watchdog_kills_blocked_callback_and_invalidates_session() -> Result<()> {
    let mut host = load("Managed.dll")?;
    host.set_timeout(Duration::from_millis(500));
    let start = Instant::now();
    assert!(matches!(
        host.send(Event::KeyDown(99)),
        Err(HostError::Timeout)
    ));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(matches!(
        host.elapse(Frame::default()),
        Err(HostError::Closed)
    ));
    Ok(())
}

#[test]
fn abrupt_exit_isolated_and_new_session_succeeds() -> Result<()> {
    let mut host = load("Managed.dll")?;
    assert!(matches!(
        host.send(Event::KeyDown(98)),
        Err(HostError::Io(_))
    ));
    assert!(matches!(
        host.elapse(Frame::default()),
        Err(HostError::Closed)
    ));
    Ok(load("Managed.dll")?.unload()?)
}
