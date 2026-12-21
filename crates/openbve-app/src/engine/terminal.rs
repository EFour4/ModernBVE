use super::*;
use crate::{
    debug::{self, Request},
    scene::inspect::{Query, aov},
};
use anyhow::{bail, ensure};
use serde_json::{Value, json};

const HELP: &str = "help status where fps jump <station or metres> pause step <ticks> dump_frame [aov] [path] filter <channel> view cab|saloon|stickers|<yaw pitch zoom>|world <x y z yaw pitch> cache.status cache.clear quit (debug hold) | r.anisotropy 1..16, r.mip_bias -2..2, r.force_mip0 r.scenery_bc7 r.taa light.legacy_glow_fix light.capsule_fit on|off, light.mode classic|enhanced|rt|pt, debug.aov final|albedo|normal|roughness|mip|clusters|gi, env.sun_date current|spring|summer|autumn|winter|YYYY-MM-DD, env.heading route|<deg>, env.look bve|photorealistic, env.sky route|physical, env.weather route|clear|sunny|partly_cloudy|cloudy|light_rain|rain|heavy_rain, env.auto_exposure env.tunnel_sky_cut env.far_fade on|off, env.headlight off|low|high";
#[derive(Default)]
pub struct Session {
    pub hold: bool,
    elapsed: f64,
    peak: f64,
    frames: u64,
    fps: f64,
    memory_clock: f64,
    over_budget: bool,
}
enum Answer {
    Now(Value),
    Frame(Query),
}
fn cache_status_json() -> Value {
    let cfg = openbve_rhi::cache::config();
    let usage = openbve_rhi::cache::disk_usage();
    let derived = openbve_formats::derived_cache::global_stats();
    let total_bytes = usage.as_ref().map_or(0, |u| u.total_bytes());
    json!({
        "enabled": cfg.enabled,
        "root": usage.as_ref().map(|u| u.root.display().to_string()),
        "max_mib": cfg.max_mib,
        "total_bytes": total_bytes,
        "total_mib": (total_bytes as f64) / (1024.0 * 1024.0),
        "shaders_bytes": usage.as_ref().map_or(0, |u| u.shaders_bytes),
        "pso_bytes": usage.as_ref().map_or(0, |u| u.pso_bytes),
        "derived_bytes": usage.as_ref().map_or(0, |u| u.derived_bytes),
        "geom_hits": derived.geom_hits,
        "geom_misses": derived.geom_misses,
        "mip_hits": derived.mip_hits,
        "mip_misses": derived.mip_misses,
        "index_hits": derived.index_hits,
        "index_misses": derived.index_misses,
        "corrupt_heals": derived.corrupt_heals,
        "evicted_files": derived.evicted_files,
        "evicted_bytes": derived.evicted_bytes,
    })
}

fn memory_json(r: &openbve_rhi::MemoryReport) -> Value {
    json!({"local_usage_mib":r.local_usage>>20,"local_budget_mib":r.local_budget>>20,
    "nonlocal_usage_mib":r.nonlocal_usage>>20,"tracked_device_mib":r.tracked_device>>20,
    "tracked_host_mib":r.tracked_host>>20,"allocations":r.allocations,"over_budget":r.over_budget()})
}
impl Engine<'_> {
    pub fn memory_report(&self) -> Option<openbve_rhi::MemoryReport> {
        self.display.memory()
    }
    /// Oversubscribed VRAM demotes resources to system memory, so every
    /// pass slows down at once. Report entering and leaving that state.
    fn watch_memory(&mut self, seconds: f64) {
        self.debug.memory_clock += seconds;
        if self.debug.memory_clock < 0.5 {
            return;
        }
        self.debug.memory_clock = 0.;
        let Some(report) = self.display.memory() else {
            return;
        };
        let over = report.over_budget();
        if over != self.debug.over_budget {
            self.debug.over_budget = over;
            debug::event(
                if over {
                    debug::Level::Warn
                } else {
                    debug::Level::Info
                },
                "rhi",
                format!(
                    "{} {}",
                    if over {
                        "VRAM over budget:"
                    } else {
                        "VRAM back within budget:"
                    },
                    report.summary()
                ),
                memory_json(&report),
            );
        }
    }
    pub fn record_frame(&mut self, seconds: f64) {
        debug::log(
            debug::Level::Trace,
            "render",
            format!("frame={} ms={:.3}", self.timings.frame, 1000. * seconds),
        );
        self.watch_memory(seconds);
        let memory = (self.debug.frames == 0 || self.debug.elapsed + seconds >= 5.)
            .then(|| self.display.memory())
            .flatten();
        let s = &mut self.debug;
        s.frames += 1;
        s.elapsed += seconds;
        s.peak = s.peak.max(seconds);
        s.fps = s.frames as f64 / s.elapsed.max(1e-6);
        if s.frames == 1 || s.elapsed >= 5. {
            let t = self.timings;
            debug::event(
                debug::Level::Info,
                "render",
                format!(
                    "{} frames, {:.1} fps, mean {:.2} ms, peak {:.2} ms",
                    s.frames,
                    s.fps,
                    1000. / s.fps,
                    s.peak * 1000.
                ),
                json!({"frames":s.frames,"fps":s.fps,"mean_ms":1000./s.fps,"peak_ms":s.peak*1000.,
                "frame":t.frame,"passes":openbve_rhi::profile::LABELS,"cpu_ms":t.cpu,"gpu_ms":t.gpu.map(|(_,v)|v),
                "gpu_frame":t.gpu.map(|(id,_)|id),"stream_cpu_ms":t.stream_cpu_ms,"stream_gpu_ms":t.stream_gpu_ms,
                "vram":memory.as_ref().map(memory_json)}),
            );
            if let Some(e) = &self.fault {
                debug::log(debug::Level::Error, "ats", e);
            } else if let Some(p) = &self.plugin {
                debug::info("ats", format!("{} IPC calls={}", p.name(), p.calls));
            }
        }
        if s.elapsed >= 5. {
            s.elapsed = 0.;
            s.frames = 0;
            s.peak = 0.;
        }
    }
    fn engine_state(&self) -> Result<Value> {
        let t = self.train()?;
        let mut v = self.display.state();
        v["backend"] = json!(self.label.split_whitespace().next());
        v["timetable"] = json!(self.timetable);
        v["track_m"] = json!(t.position());
        v["speed_kmh"] = json!(t.speed() * 3.6);
        v["time_seconds"] = json!(self.world.time());
        v["ticks"] = json!(self.world.ticks());
        v["paused"] = json!(self.ui.paused());
        v["view"] = json!(format!("{:?}", self.camera));
        v["fps"] = json!(self.debug.fps);
        let timing = self.timings;
        v["timings"] = json!({"passes":openbve_rhi::profile::LABELS,"cpu_ms":timing.cpu,"gpu_ms":timing.gpu.map(|(_,v)|v),"gpu_frame":timing.gpu.map(|(id,_)|id),"frame":timing.frame});
        v["preceding"]=self.world.preceding(self.id).map(|p|json!({"rear_m":p.rear,"gap_m":p.rear-t.position(),"speed_mps":p.speed_mps,"rail":p.rail.0})).unwrap_or(Value::Null);
        v["contacts"] = json!(self.world.contacts());
        v["door_interlock"] = json!(self.plugin.as_ref().map(|p| format!("{:?}", p.interlock)));
        v["ats"] = json!({"worker":self.plugin.as_ref().map(|p|p.name()),"error":self.fault});
        v["derived_cache"] = cache_status_json();
        Ok(v)
    }
    pub fn service_debug(&mut self, wait: bool) -> bool {
        if self.display.inspector().pending.is_some() {
            return true;
        }
        let Some(request) = debug::receive(wait) else {
            return false;
        };
        self.dispatch(request);
        true
    }
    pub fn command(&mut self, line: String) {
        self.dispatch(Request::command(line));
    }
    fn dispatch(&mut self, request: Request) {
        match self.answer(&request) {
            Ok(Answer::Frame(query)) => {
                let pending = &mut self.display.inspector().pending;
                if pending.is_some() {
                    request.complete(Err(anyhow::anyhow!("frame request already pending")));
                } else {
                    *pending = Some((request, query));
                }
            }
            Ok(Answer::Now(value)) => request.complete(Ok(value)),
            Err(error) => request.complete(Err(error)),
        }
    }
    fn answer(&mut self, r: &Request) -> Result<Answer> {
        let args = &r.args;
        match r.name.as_str() {
            "get_engine_state" => Ok(Answer::Now(self.engine_state()?)),
            "tail_logs" => {
                let filter = args["filter"].as_str().unwrap_or("all");
                let logs = debug::file_tail(filter, args["count"].as_u64().unwrap_or(50) as usize)?;
                Ok(Answer::Now(
                    json!({"logs":logs,"f9":self.ui.load_log.get(),"audio":self.ui.audio_error,"ats":self.fault}),
                ))
            }
            "capture_aov" => self.capture(
                args["aov"].as_str().unwrap_or("final"),
                args["path"].as_str(),
            ),
            "inspect_pixel" => {
                let coord = |key: &str| {
                    args[key]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .context("expected unsigned x, y")
                };
                Ok(Answer::Frame(Query::Pixel([coord("x")?, coord("y")?])))
            }
            "inspect_lights_near" => {
                let m = args["m"].as_f64().context("expected m")?;
                let radius = args["radius"].as_f64().unwrap_or(30.);
                ensure!(
                    m.abs() <= 1e6 && (0.0..=10000.).contains(&radius),
                    "invalid location or radius"
                );
                Ok(Answer::Frame(Query::Lights(m, radius)))
            }
            "exec_command" => {
                self.execute_line(args["command"].as_str().context("expected command")?.trim())
            }
            _ => bail!("unknown tool"),
        }
    }
    fn capture(&self, kind: &str, path: Option<&str>) -> Result<Answer> {
        Ok(Answer::Frame(Query::Capture(
            aov(kind)?,
            path.map(Into::into),
        )))
    }
    fn execute_line(&mut self, line: &str) -> Result<Answer> {
        let (cmd, value) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(k, v)| (k, v.trim()));
        debug::log(debug::Level::Debug, "sim", format!("> {line}"));
        let response = match cmd {
            "help" => HELP.into(),
            "status" => self.engine_state()?.to_string(),
            "where" => format!(
                "{:.3} m {:?} {}",
                self.train()?.position(),
                self.camera,
                self.display.state()["camera"]
            ),
            "fps" => format!("{:.1} fps", self.debug.fps),
            "filter" => {
                self.ui.console.filter(value)?;
                format!("filter {value}")
            }
            "pause" => {
                self.ui.pause = !self.ui.pause;
                format!("paused={}", self.ui.pause)
            }
            "step" => {
                let n = value.parse::<u32>()?;
                ensure!((1..=1200).contains(&n), "expected 1..1200 ticks");
                self.ui.pause = true;
                for _ in 0..n {
                    self.tick()?;
                }
                self.ui.elapsed += f64::from(n) / f64::from(HZ);
                format!("ticks={} paused", self.world.ticks())
            }
            "timetable" => {
                self.input(Action::ToggleTimetable)?;
                format!("timetable={}", self.timetable)
            }
            "jump" | "jump_frame" => {
                let (value, path) = if cmd == "jump_frame" {
                    let (v, p) = value
                        .split_once(' ')
                        .context("jump_frame station_or_m path.png")?;
                    (v, Some(p))
                } else {
                    (value, None)
                };
                if let Ok(m) = value.trim_end_matches('m').parse::<f64>() {
                    let controls = self.world.seek(self.id, openbve_math::TrackDistance(m))?;
                    self.finish_jump(controls)?;
                } else {
                    let index = self
                        .route
                        .stations
                        .iter()
                        .position(|s| s.name.eq_ignore_ascii_case(value))
                        .context("station not found")?;
                    self.jump(index, false)?;
                }
                if let Some(path) = path {
                    self.input(Action::Camera(Camera::Track))?;
                    return Ok(Answer::Frame(Query::FirstFrame(
                        path.into(),
                        self.timetable,
                    )));
                }
                format!("jumped to {:.3} m", self.train()?.position())
            }
            "view" => {
                match value {
                    "saloon" | "stickers" => {
                        self.input(Action::Camera(Camera::Exterior))?;
                        self.capture_side(value)?;
                    }
                    s if s.starts_with("world ") => {
                        let coords = s
                            .split_whitespace()
                            .skip(1)
                            .map(str::parse::<f64>)
                            .collect::<Result<Vec<_>, _>>()?;
                        let &[x, y, z, yaw, pitch] = coords.as_slice() else {
                            bail!("expected world x y z yaw pitch")
                        };
                        ensure!(
                            coords.iter().all(|v| v.is_finite() && v.abs() <= 1.0e7)
                                && yaw.abs() <= 360.
                                && pitch.abs() < 90.,
                            "view out of range"
                        );
                        self.input(Action::Camera(Camera::Exterior))?;
                        self.inspect_view([x, y, z], yaw, pitch)?;
                    }
                    "cab" => {
                        self.input(Action::Camera(Camera::Cab))?;
                        self.set_cab_view([0., 0., 1.]);
                    }
                    _ => {
                        let v = value
                            .split_whitespace()
                            .map(str::parse::<f64>)
                            .collect::<Result<Vec<_>, _>>()?;
                        let &[yaw, pitch, zoom] = v.as_slice() else {
                            bail!("expected yaw pitch zoom")
                        };
                        ensure!(
                            yaw.abs() <= 360. && pitch.abs() < 90. && (0.5..=10.).contains(&zoom),
                            "view out of range"
                        );
                        self.input(Action::Camera(Camera::Cab))?;
                        self.set_cab_view([yaw, pitch, zoom]);
                    }
                }
                format!("view {value}")
            }
            "dump_frame" => {
                if value.is_empty() {
                    return self.capture("final", None);
                }
                let (key, path) = value
                    .split_once(char::is_whitespace)
                    .map_or((value, None), |(k, v)| (k, Some(v.trim())));
                if value.to_ascii_lowercase().ends_with(".png") && aov(key).is_err() {
                    return self.capture("final", Some(value));
                }
                return self.capture(key, path);
            }
            "cache.status" => {
                let mut payload = cache_status_json();
                let state = self.display.state();
                payload["pipeline_cache"] = state["pipeline_cache"].clone();
                payload["rebar"] = state["rebar"].clone();
                payload.to_string()
            }
            "cache.clear" => {
                let freed = openbve_rhi::cache::clear()?;
                openbve_formats::derived_cache::clear_global_index();
                openbve_formats::derived_cache::reset_global_stats();
                json!({
                    "cleared": true,
                    "freed_bytes": freed,
                    "freed_mib": (freed as f64) / (1024.0 * 1024.0),
                })
                .to_string()
            }
            "quit" if self.debug.hold => {
                self.debug.hold = false;
                "leaving debug hold".into()
            }
            _ => {
                let settings = self.display.inspector().settings.change(cmd, value)?;
                self.display.configure(settings)?;
                if cmd == "light.mode" {
                    let state = self.display.state();
                    self.label = format!(
                        "{} {} {} {} FG:{}",
                        self.label.split_whitespace().next().unwrap_or_default(),
                        state["rt"].as_str().unwrap_or_default(),
                        settings.mode,
                        state["upscaler"].as_str().unwrap_or_default(),
                        state["frame_generation"].as_str().unwrap_or_default()
                    );
                }
                format!("{cmd} {value}")
            }
        };
        Ok(Answer::Now(json!(response)))
    }
}

#[cfg(test)]
mod cache_command_tests {
    use super::*;

    #[test]
    fn cache_status_json_reflects_active_root_and_usage() -> Result<()> {
        let _guard = crate::CACHE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        struct RestoreCache(openbve_rhi::cache::CacheConfig);
        impl Drop for RestoreCache {
            fn drop(&mut self) {
                openbve_rhi::cache::configure(self.0.clone());
                crate::sync_derived_cache();
            }
        }
        let _restore = RestoreCache(openbve_rhi::cache::config());
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("cache");
        openbve_rhi::cache::write_atomic(&root.join("derived").join("a.mbvedrv"), &[7u8; 4096])?;
        openbve_rhi::cache::configure(openbve_rhi::cache::CacheConfig {
            root: Some(root.clone()),
            enabled: true,
            max_mib: 1024,
            ..Default::default()
        });
        openbve_formats::derived_cache::configure_global(None);
        let status = cache_status_json();
        assert_eq!(status["enabled"], json!(true));
        assert_eq!(status["max_mib"], json!(1024));
        assert_eq!(status["derived_bytes"], json!(4096));
        assert_eq!(status["total_bytes"], json!(4096));
        let freed = openbve_rhi::cache::clear()?;
        assert_eq!(freed, 4096);
        assert_eq!(cache_status_json()["total_bytes"], json!(0));
        Ok(())
    }
}
