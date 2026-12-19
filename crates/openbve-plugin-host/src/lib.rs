//! The simulator never loads a train DLL. One disposable worker owns each plugin.
//! The API follows OpenBveApi.Runtime and TrainManager's ProxyPlugin/NetPlugin.
//! Call `unload` for graceful teardown. Dropping the host terminates the worker.
#![forbid(unsafe_code)]

mod wire;

/// Locate an x86 worker and its managed API as a pair, never via the train's working directory.
pub fn worker_for(executable: &Path) -> Option<std::path::PathBuf> {
    let dir = executable.parent()?;
    let mut roots = vec![dir.to_owned(), dir.join("worker")];
    if dir.ends_with("deps")
        && let Some(profile) = dir.parent()
    {
        roots.push(profile.to_owned());
        roots.push(profile.join("worker"));
        if let Some(target) = profile.parent().filter(|p| p.ends_with("target")) {
            roots.extend([target.join("debug"), target.join("release")]);
        }
    }
    roots.into_iter().find_map(|root| {
        let worker = root.join("openbve-plugin-worker.exe");
        (worker.is_file() && root.join("OpenBveApi.dll").is_file()).then_some(worker)
    })
}

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::Duration;
use thiserror::Error;
use wire::Request;

#[derive(Debug, Error)]
pub enum HostError {
    #[error("plugin worker pipe or process failed: {0}")]
    Io(#[from] io::Error),
    #[error("plugin worker exceeded the watchdog deadline")]
    Timeout,
    #[error("plugin worker is no longer running")]
    Closed,
    #[error("invalid plugin IPC: {0}")]
    Protocol(&'static str),
    #[error("plugin callback failed: {0}")]
    Plugin(String),
}

#[derive(Clone, Copy, Debug, Default)]
#[repr(i32)]
pub enum BrakeType {
    #[default]
    StraightAir = 0,
    ElectricCommand = 1,
    AutomaticAir = 2,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VehicleSpecs {
    pub power_notches: i32,
    pub brake_type: BrakeType,
    /// Includes hold, excludes emergency.
    pub brake_notches: i32,
    pub hold_brake: bool,
    pub loco_brake: bool,
    pub cars: i32,
    pub headlight_states: i32,
}

#[derive(Clone, Copy, Debug)]
#[repr(i32)]
pub enum Initialization {
    OnService = -1,
    OnEmergency = 0,
    OffEmergency = 1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Horn {
    Primary = 1,
    Secondary = 2,
    Music = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Doors {
    None = 0,
    Left = 1,
    Right = 2,
    Both = 3,
}

#[derive(Clone, Copy, Debug)]
pub struct Signal {
    pub aspect: i32,
    pub distance: f64,
}

/// OpenBveApi.Runtime.Station selected for the number of cars in this consist.
#[derive(Debug, Default)]
pub struct Station {
    pub name: String,
    pub arrival: f64,
    pub departure: f64,
    pub dwell: f64,
    pub position: f64,
    pub stop: f64,
    pub forward: f64,
    pub backward: f64,
    pub force_stop: bool,
    pub left: bool,
    pub right: bool,
    pub stop_mode: i32,
    pub kind: i32,
}

#[derive(Debug)]
pub struct RouteSection {
    pub position: f64,
    pub permissive: bool,
    pub value_based: bool,
    pub aspects: Vec<(i32, f64)>,
}
#[derive(Debug)]
pub enum Event {
    Sections(Vec<RouteSection>),
    SectionState(Vec<i32>),
    /// Supply ElapseData.Stations once before the first managed Elapse.
    Stations(Vec<Station>),
    Initialize(Initialization),
    SetPower(i32),
    SetBrake(i32),
    SetReverser(i32),
    KeyDown(i32),
    KeyUp(i32),
    HornBlow(Horn),
    DoorChange(Doors, Doors),
    SetSignal(Vec<Signal>),
    SetBeaconData {
        kind: i32,
        optional: i32,
        signal: Signal,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Handles {
    pub reverser: i32,
    pub power: i32,
    pub brake: i32,
    pub loco_brake: i32,
    pub const_speed: bool,
    pub hold_brake: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(i32)]
pub enum DoorInterlock {
    #[default]
    Unlocked,
    Left,
    Right,
    Locked,
}

#[derive(Clone, Copy, Debug)]
pub struct Preceding {
    pub rear: f64,
    pub speed_mps: f64,
}

/// Location in metres and pressures in Pa. The worker converts speed and time
/// to km/h and wrapped milliseconds only at the native ATS boundary.
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    pub preceding: Option<Preceding>,
    pub interlock: DoorInterlock,
    pub location: f64,
    pub speed_mps: f64,
    pub bc: f64,
    pub mr: f64,
    pub er: f64,
    pub bp: f64,
    pub sap: f64,
    pub radius: f64,
    pub cant: f64,
    pub pitch: f64,
    pub total_seconds: f64,
    pub elapsed_seconds: f64,
    pub handles: Handles,
}

#[derive(Debug)]
pub struct Output {
    /// Zero-based explicit route section and authored aspect number.
    pub wayside: Vec<(usize, i32)>,
    pub interlock: DoorInterlock,
    /// ElapseData.DisableTimeAcceleration is sampled on every plugin tick.
    pub disable_time_acceleration: bool,
    pub handles: Handles,
    pub panel: Vec<i32>,
    pub sound: [i32; 256],
}

const DEPTH: usize = 16;
type Response = Result<Option<Output>, HostError>;

pub struct PluginHost {
    child: Option<Child>,
    requests: SyncSender<Request>,
    responses: Receiver<Response>,
    timeout: Duration,
}

impl PluginHost {
    pub fn load(
        worker: &Path,
        plugin: &Path,
        specs: VehicleSpecs,
        mode: Initialization,
        timeout: Duration,
    ) -> Result<Self, HostError> {
        let plugin = std::path::absolute(plugin)?;
        let folder = plugin
            .parent()
            .ok_or(HostError::Protocol("missing train folder"))?;
        Self::load_in(worker, &plugin, folder, specs, mode, timeout)
    }

    pub fn load_in(
        worker: &Path,
        plugin: &Path,
        train_folder: &Path,
        specs: VehicleSpecs,
        mode: Initialization,
        timeout: Duration,
    ) -> Result<Self, HostError> {
        let mut command = Command::new(std::path::absolute(worker)?);
        // Relative plugin writes must stay with the worker's train copy,
        // independent of where the user started the desktop application.
        command
            .current_dir(train_folder)
            .arg(std::path::absolute(plugin)?)
            .arg(std::path::absolute(train_folder)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        // Fixed-size ring buffers on both ends of the pipe pump. Only the pump
        // blocks in OS reads/writes, so a stalled reader also hits the watchdog.
        let (requests, rx) = mpsc::sync_channel(DEPTH);
        let (tx, responses) = mpsc::sync_channel(DEPTH);
        let mut host = Self {
            child: Some(child),
            requests,
            responses,
            timeout,
        };
        let process = host.child.as_mut().ok_or(HostError::Closed)?;
        let mut input = process.stdin.take().ok_or(HostError::Closed)?;
        let mut output = process.stdout.take().ok_or(HostError::Closed)?;
        std::thread::Builder::new()
            .name("ats-pipe".into())
            .spawn(move || {
                for (sequence, request) in rx.into_iter().enumerate() {
                    let last = matches!(request, Request::Unload);
                    let reply = wire::exchange(&mut input, &mut output, sequence as u32, request);
                    let failed = reply.is_err();
                    if tx.send(reply).is_err() || failed || last {
                        break;
                    }
                }
            })?;
        host.batch([
            Request::Load,
            Request::Specs(specs),
            Request::Event(Event::Initialize(mode)),
        ])?;
        Ok(host)
    }

    /// Allows tighter frame deadlines after CLR startup and DLL loading.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn send(&mut self, event: Event) -> Result<(), HostError> {
        self.send_all([event])
    }

    /// Preserve callback order, keeping at most DEPTH outstanding callbacks.
    pub fn send_all(&mut self, events: impl IntoIterator<Item = Event>) -> Result<(), HostError> {
        self.batch(events.into_iter().map(Request::Event))?;
        Ok(())
    }

    pub fn elapse(&mut self, frame: Frame) -> Result<Output, HostError> {
        self.batch([Request::Elapse(frame)])?
            .ok_or(HostError::Protocol("missing Elapse output"))
    }

    pub fn unload(mut self) -> Result<(), HostError> {
        self.batch([Request::Unload])?;
        // The callback completed and the pipe thread closed both handles.
        // DLL_PROCESS_DETACH can deadlock on a legacy plugin's own threads.
        // Give the isolated worker a bounded grace period and always reap it.
        let start = std::time::Instant::now();
        let child = self.child.as_mut().ok_or(HostError::Closed)?;
        while start.elapsed() < Duration::from_millis(250) {
            if let Some(status) = child.try_wait()? {
                self.child = None;
                return if status.success() {
                    Ok(())
                } else {
                    Err(HostError::Plugin(format!(
                        "worker exit after unload: {status}"
                    )))
                };
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        eprintln!(
            "ATS worker {} still detaching after unload, reaping",
            child.id()
        );
        child.kill()?;
        child.wait()?;
        self.child = None;
        Ok(())
    }

    fn batch(&mut self, requests: impl IntoIterator<Item = Request>) -> Response {
        if self.child.is_none() {
            return Err(HostError::Closed);
        }
        let result = self.dispatch(requests);
        if result.is_err() {
            self.stop();
        }
        result
    }

    fn dispatch(&self, requests: impl IntoIterator<Item = Request>) -> Response {
        let mut pending = 0;
        let mut last = None;
        for request in requests {
            if pending == DEPTH {
                self.receive()?;
                pending -= 1;
            }
            // A response frees a slot, so this send can never block.
            if self.requests.try_send(request).is_err() {
                // The pump may already have queued a plugin error for an
                // earlier call in the batch. Preserve that diagnostic.
                for _ in 0..pending {
                    self.receive()?;
                }
                return Err(HostError::Closed);
            }
            pending += 1;
        }
        for _ in 0..pending {
            last = self.receive()?;
        }
        Ok(last)
    }

    fn receive(&self) -> Response {
        self.responses
            .recv_timeout(self.timeout)
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => HostError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => HostError::Closed,
            })?
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if child.kill().is_ok() {
                let _ = child.wait();
            } else {
                // Don't let a failed terminate operation bypass the watchdog.
                let _ = child.try_wait();
            }
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.stop();
    }
}
