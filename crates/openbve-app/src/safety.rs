#[path = "safety/package.rs"]
mod package;
#[path = "safety/replay.rs"]
pub mod replay;

use anyhow::{Context, Result};
use openbve_formats::{
    cab::read_ats,
    route::{Route, Side, StationType, StopMode},
    train::{BrakeSystem, HandleType, TrainDat},
};
use openbve_math::TrackDistance;
use openbve_plugin_host::{
    BrakeType, Doors, Event, Frame, Handles, Initialization, PluginHost, Signal, Station,
    VehicleSpecs,
};
use openbve_sim::{Beacon, Controls, Direction, STEP, Train, TrainId};
pub(crate) use package::check_capture;
use std::{env, path::Path, time::Duration};

pub fn brake_limit(dat: &TrainDat) -> u32 {
    if dat.brake.system == BrakeSystem::AutomaticAir {
        2
    } else {
        dat.handles.brake
    }
}

fn specs(dat: &TrainDat) -> Result<VehicleSpecs> {
    let hold = dat.devices.hold_brake && dat.brake.system != BrakeSystem::AutomaticAir;
    Ok(VehicleSpecs {
        power_notches: dat.handles.power.try_into()?,
        brake_type: match dat.brake.system {
            BrakeSystem::AutomaticAir => BrakeType::AutomaticAir,
            BrakeSystem::StraightAir => BrakeType::StraightAir,
            BrakeSystem::ElectricCommand => BrakeType::ElectricCommand,
        },
        brake_notches: i32::try_from(brake_limit(dat))?
            .checked_add(i32::from(hold))
            .filter(|n| *n < i32::MAX)
            .context("invalid brake notch count")?,
        hold_brake: hold,
        loco_brake: dat.brake.locomotive.is_some(),
        cars: (dat.car.motors + dat.car.trailers).try_into()?,
        headlight_states: 0,
    })
}

fn handles(c: Controls, s: VehicleSpecs) -> Handles {
    Handles {
        reverser: match c.direction {
            Direction::Forward => 1,
            Direction::Neutral => 0,
            Direction::Reverse => -1,
        },
        power: c.power as i32,
        hold_brake: s.hold_brake && c.hold && !c.emergency && c.brake == 0,
        brake: if c.emergency {
            s.brake_notches + 1
        } else {
            (c.brake as i32 + i32::from((c.brake > 0 || c.hold) && s.hold_brake))
                .min(s.brake_notches)
        },
        ..Default::default()
    }
}

// Plugin.cs:103–127 builds the station list exactly once for ElapseData.
// The runtime's mode numbers differ from the parser enum declaration order.
fn stations(route: &Route, t: &Train) -> Vec<Station> {
    route
        .stations
        .iter()
        .map(|s| {
            let marker = t.station_stop(s);
            Station {
                name: s.name.clone(),
                arrival: s.arrival.unwrap_or(-1.),
                departure: s.departure.unwrap_or(-1.),
                dwell: s.dwell,
                position: s.position.0,
                stop: marker.map_or(-1., |m| m.position.0),
                forward: marker.map_or(-1., |m| m.forward),
                backward: marker.map_or(-1., |m| m.backward),
                force_stop: s.force_stop,
                left: matches!(s.doors, Side::Left | Side::Both),
                right: matches!(s.doors, Side::Right | Side::Both),
                stop_mode: match s.stop_mode {
                    StopMode::AllStop => 0,
                    StopMode::AllPass => 1,
                    StopMode::PlayerStop => 2,
                    StopMode::PlayerPass => 3,
                    StopMode::PlayerRequest => 5,
                },
                kind: match s.kind {
                    StationType::Normal => 0,
                    StationType::ChangeEnds => 1,
                    StationType::Terminal => 2,
                    StationType::Request => 3,
                    StationType::Jump(_) => 4,
                },
            }
        })
        .collect()
}

fn apply(h: Handles, s: VehicleSpecs, d: &TrainDat) -> Controls {
    let emergency = h.brake > s.brake_notches || h.brake < 0;
    let brake = (h.brake.clamp(0, s.brake_notches) - i32::from(s.hold_brake)).max(0) as u32;
    Controls {
        direction: match h.reverser {
            1 => Direction::Forward,
            -1 => Direction::Reverse,
            _ => Direction::Neutral,
        },
        power: if emergency || (d.handles.kind == HandleType::Single && h.brake != 0) {
            0
        } else {
            h.power.clamp(0, s.power_notches) as u32
        },
        brake,
        hold: s.hold_brake && !emergency && brake == 0 && (h.brake == 1 || h.hold_brake),
        emergency,
    }
}

pub struct Safety {
    host: PluginHost,
    // Drop the host before its private DLLs and configuration.
    initialization: Initialization,
    _session: package::Session,
    specs: VehicleSpecs,
    last: Option<Handles>,
    doors: Doors,
    aspects: Vec<i32>,
    section: Option<usize>,
    pub events: Vec<Event>,
    pub panel: Vec<i32>,
    pub wayside: Vec<(usize, i32)>,
    blocks: Vec<i32>,
    pub disable_time_acceleration: bool,
    pub sound: [i32; 256],
    pub calls: u64,
    pub returned: Handles,
    pub preceding: Option<openbve_plugin_host::Preceding>,
    pub interlock: openbve_plugin_host::DoorInterlock,
}

impl Safety {
    pub fn observe(&mut self, train: Option<openbve_sim::traffic::Vehicle>) {
        self.preceding = train.map(|v| openbve_plugin_host::Preceding {
            rear: v.rear,
            speed_mps: v.speed_mps,
        });
    }
    pub fn unlocked(&self) -> Side {
        use openbve_plugin_host::DoorInterlock::*;
        match self.interlock {
            Unlocked => Side::Both,
            Left => Side::Left,
            Right => Side::Right,
            Locked => Side::None,
        }
    }
    pub fn name(&self) -> &str {
        self._session
            .plugin
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ATS")
    }
    #[cfg(test)]
    pub fn load(folder: &Path, d: &TrainDat) -> Result<Self> {
        Self::load_configured(folder, d, None, None)
    }
    pub fn load_configured(
        folder: &Path,
        d: &TrainDat,
        path: Option<&Path>,
        change: Option<i32>,
    ) -> Result<Self> {
        let plugin = match path {
            Some(p) => p.to_path_buf(),
            None => read_ats(folder, None)?.0,
        };
        let initialization = match change {
            Some(0) => Initialization::OnEmergency,
            Some(1) => Initialization::OffEmergency,
            _ => Initialization::OnService,
        };
        let worker = match env::var_os("OPENBVE_PLUGIN_WORKER") {
            Some(path) => path.into(),
            None => openbve_plugin_host::worker_for(&env::current_exe()?)
                .context("missing openbve-plugin-worker.exe or OpenBveApi.dll beside ModernBVE or in worker/")?,
        };
        let specs = specs(d)?;
        let session = package::Session::new(folder, &plugin)?;
        let mut host = PluginHost::load_in(
            &worker,
            &session.plugin,
            &session.train,
            specs,
            initialization,
            Duration::from_secs(5),
        )
        .with_context(|| format!("loading {} using {}", plugin.display(), worker.display()))?;
        host.set_timeout(Duration::from_millis(500));
        Ok(Self {
            host,
            initialization,
            _session: session,
            specs,
            last: None,
            doors: Doors::None,
            aspects: Vec::new(),
            section: None,
            events: Vec::new(),
            panel: Vec::new(),
            wayside: Vec::new(),
            blocks: Vec::new(),
            disable_time_acceleration: false,
            sound: [0; 256],
            calls: 0,
            returned: Handles::default(),
            preceding: None,
            interlock: Default::default(),
        })
    }
    pub fn initialize(&mut self) {
        self.wayside.clear();
        self.interlock = Default::default();
        self.last = None;
        self.section = None;
        self.aspects.clear();
        self.events.clear();
        self.events.push(Event::Initialize(self.initialization));
    }
    pub fn beacon(&mut self, b: Beacon) {
        self.events.push(Event::SetBeaconData {
            kind: b.kind,
            optional: b.data,
            signal: Signal {
                aspect: b.aspect.unwrap_or(if b.section < 0 { -1 } else { 0 }),
                distance: b.distance.unwrap_or(f64::MAX),
            },
        })
    }
    pub fn unload(mut self) -> Result<()> {
        // Native Dispose may join the simulator plug-in's own helper process.
        // Keep the tight Elapse watchdog while allowing orderly shutdown.
        self.host.set_timeout(Duration::from_secs(5));
        Ok(self.host.unload()?)
    }
    pub fn update(
        &mut self,
        route: &Route,
        id: TrainId,
        t: &Train,
        signals: &[openbve_sim::Signal],
        c: Controls,
        time: f64,
    ) -> Result<Controls> {
        if self.calls == 0 && !route.sections.is_empty() {
            self.events.push(Event::Sections(
                route
                    .sections
                    .iter()
                    .map(|s| openbve_plugin_host::RouteSection {
                        position: s.position.0,
                        permissive: s.permissive,
                        value_based: s.value_based,
                        aspects: s
                            .aspects
                            .iter()
                            .map(|n| {
                                (
                                    *n,
                                    route
                                        .settings
                                        .signal_speeds
                                        .get(n)
                                        .copied()
                                        .unwrap_or(f64::INFINITY),
                                )
                            })
                            .collect(),
                    })
                    .collect(),
            ));
        }
        if signals
            .iter()
            .map(|s| s.block_aspect)
            .ne(self.blocks.iter().copied())
        {
            self.blocks = signals.iter().map(|s| s.block_aspect).collect();
            self.events.push(Event::SectionState(self.blocks.clone()));
        }
        if self.calls == 0 && !route.stations.is_empty() {
            self.events.push(Event::Stations(stations(route, t)));
        }
        let mut h = handles(c, self.specs);
        h.loco_brake = t.loco_brake().try_into()?;
        h.const_speed = t.constant_speed();
        if self.last.is_none_or(|p| h.reverser != p.reverser) {
            self.events.push(Event::SetReverser(h.reverser));
        }
        if self.last.is_none_or(|p| h.power != p.power) {
            self.events.push(Event::SetPower(h.power));
        }
        if self.last.is_none_or(|p| h.brake != p.brake) {
            self.events.push(Event::SetBrake(h.brake));
        }
        self.last = Some(h);
        let doors = match t.doors.fraction().map(|v| v > 0.) {
            [true, true] => Doors::Both,
            [true, false] => Doors::Left,
            [false, true] => Doors::Right,
            _ => Doors::None,
        };
        if doors != self.doors {
            self.events.push(Event::DoorChange(self.doors, doors));
            self.doors = doors;
        }
        // TrainBase.UpdatePlugin looks ahead to the first stop aspect or 16 sections.
        let front = t.position();
        let section = route.sections.partition_point(|s| s.position.0 <= front);
        let mut data = Vec::new();
        for (s, sig) in route
            .sections
            .iter()
            .zip(signals)
            .skip(section.saturating_sub(1))
            .take(16)
        {
            let aspect = sig.aspect_for(id);
            data.push(Signal {
                aspect,
                distance: s.position.0 - front,
            });
            if aspect == 0 {
                break;
            }
        }
        if !data.is_empty()
            && (Some(section) != self.section
                || data
                    .iter()
                    .map(|s| s.aspect)
                    .ne(self.aspects.iter().copied()))
        {
            self.section = Some(section);
            self.aspects = data.iter().map(|s| s.aspect).collect();
            self.events.push(Event::SetSignal(data));
        }
        if !self.events.is_empty() {
            self.host.send_all(self.events.drain(..))?;
        }
        let d = t.specification();
        let car = t.cars().get(d.cab.car.0).context("driver car")?;
        let p = car.brake.pressures();
        let first = t.cars().first().context("leading car")?;
        let center = t
            .render(openbve_formats::train::CarIndex(0), 1.)
            .context("leading car position")?;
        let track = route.track.follow(
            TrackDistance(center.position.0 + first.axle_offsets()[1]),
            false,
        )?;
        let output = self.host.elapse(Frame {
            location: front,
            preceding: self.preceding,
            interlock: self.interlock,
            speed_mps: car.perceived_speed,
            bc: p.cylinder,
            mr: p.main,
            er: p.equalizing,
            bp: p.pipe,
            sap: p.straight,
            radius: track.radius,
            cant: track.cant,
            pitch: track.pitch_per_mille,
            total_seconds: time,
            elapsed_seconds: STEP,
            handles: h,
        })?;
        self.calls += 1;
        if self.calls == 1 {
            eprintln!(
                "ATS {} first Elapse succeeded, panel slots={}",
                self.name(),
                output.panel.len()
            );
        }
        self.wayside = output.wayside;
        self.interlock = output.interlock;
        self.returned = output.handles;
        self.disable_time_acceleration = output.disable_time_acceleration;
        self.panel = output.panel;
        self.sound = output.sound;
        Ok(apply(self.returned, self.specs, d))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn combined_hold_notches_match_plugin_get_handles() -> Result<()> {
        let mut dat = openbve_formats::train::parse_train_dat(include_str!("../demo/train.dat"))?;
        dat.handles.kind = HandleType::Single;
        dat.handles.brake = 2;
        dat.brake.system = BrakeSystem::ElectricCommand;
        dat.devices.hold_brake = true;
        let s = specs(&dat)?;
        for (brake, hold, emergency, wire) in [
            (0, false, false, 0),
            (0, true, false, 1),
            (1, false, false, 2),
            (2, false, false, 3),
            (2, false, true, 4),
        ] {
            let c = Controls {
                brake,
                hold,
                emergency,
                ..Default::default()
            };
            let h = handles(c, s);
            assert_eq!((h.brake, h.hold_brake), (wire, hold));
            assert_eq!(apply(h, s, &dat), c);
            assert_eq!(
                apply(
                    Handles {
                        hold_brake: false,
                        ..h
                    },
                    s,
                    &dat
                ),
                c
            );
        }
        Ok(())
    }
    #[test]
    fn air_hold_and_emergency_match_plugin_get_handles() -> Result<()> {
        let mut dat = openbve_formats::train::parse_train_dat(include_str!("../demo/train.dat"))?;
        dat.handles.brake = 8;
        let mut input = Controls {
            brake: 2,
            ..Controls::default()
        };
        for (system, hold, service, emergency) in [
            (BrakeSystem::AutomaticAir, false, 2, 3),
            (BrakeSystem::ElectricCommand, false, 2, 9),
            (BrakeSystem::StraightAir, true, 3, 10),
        ] {
            dat.brake.system = system;
            dat.devices.hold_brake = hold;
            let specs = specs(&dat)?;
            input.emergency = false;
            let output = handles(input, specs);
            assert_eq!(output.brake, service);
            assert_eq!(apply(output, specs, &dat), input);
            input.emergency = true;
            assert_eq!(handles(input, specs).brake, emergency);
        }
        Ok(())
    }
}
