#![forbid(unsafe_code)]

#[cfg(not(target_pointer_width = "64"))]
compile_error!("The ModernBVE desktop application requires a 64-bit target.");

// In one test process two validation suites would create overlapping
// debug devices on the same Windows adapter. Keep their lifetimes disjoint.
#[cfg(all(test, windows))]
static GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
const MODERNBVE_VERSION_DISPLAY: &str = "ModernBVE v1.14.1.4rs beta 4 Hotfix 1";
mod assets;
mod launcher;
mod overlay;
mod ui;
mod update;
enum Next {
    Exit,
    Menu(bool),
    Start(std::path::PathBuf, std::path::PathBuf, bool),
}
#[derive(Default)]
struct Events {
    window: Option<winit::event_loop::EventLoop<()>>,
    updates: update::Updater,
}
fn events(
    slot: &mut Option<winit::event_loop::EventLoop<()>>,
) -> Result<&mut winit::event_loop::EventLoop<()>> {
    if slot.is_none() {
        *slot = Some(winit::event_loop::EventLoop::new()?);
    }
    slot.as_mut().context("event loop unavailable")
}
mod cli;
mod crash;
mod debug;
mod desktop;
mod engine;
mod env_config;
mod hardware;
mod lighting_rules;
mod safety;
mod scene;
mod sound;

use anyhow::{Context, Result};
use cli::{Backend, Options};
use engine::{Action, Camera, Engine};
use openbve_formats::{
    route::{Route, parse_route, read_route},
    train::{TrainDat, parse_train_dat, read_extensions_cfg, read_train_dat},
    vfs::AssetVfs,
};
use openbve_render::lighting::LitRenderer;
use openbve_rhi::{AccelerationDevice, Adapter, AdapterPreference};
use openbve_sim::Train;
use scene::{Graphics, Sources};
use std::{env, path::Path};

fn temporal_warning(error: &impl std::fmt::Display) -> String {
    let message = format!("Temporal reconstruction disabled. Using native TAA ({error})");
    debug::log(debug::Level::Warn, "rhi", &message);
    message
}

fn demo_route() -> Result<Route> {
    Ok(parse_route(
        &env::current_exe()?.with_file_name("demo").join("route.csv"),
        include_str!("../demo/route.csv"),
        1,
    )?)
}
#[cfg(test)]
#[path = "safety/traffic_tests.rs"]
mod traffic_tests;
fn demo_train() -> Result<TrainDat> {
    Ok(parse_train_dat(include_str!("../demo/train.dat"))?)
}

type Config = openbve_formats::interface::Options;

fn device_settings(config: &Config) -> openbve_rhi::GraphicsSettings {
    let anisotropy = if config
        .get("quality", "interpolation")
        .is_none_or(|v| v.eq_ignore_ascii_case("AnisotropicFiltering"))
    {
        config
            .get("quality", "anisotropicFilteringLevel")
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|v| (1..=16).contains(v))
            .unwrap_or(16)
    } else {
        1
    };
    openbve_rhi::GraphicsSettings {
        vsync: !config
            .get("display", "vsync")
            .is_some_and(|v| v.eq_ignore_ascii_case("false") || v == "0"),
        anisotropy,
    }
}

fn shadow_resolution(config: &Config) -> u32 {
    match config.get("quality", "shadowresolution") {
        Some("Medium") => 1024,
        Some("High") => 2048,
        Some("Ultra") => 4096,
        _ => 512,
    }
}
fn scene_settings(
    config: &Config,
    reconstruction: openbve_rhi::Reconstruction,
) -> (assets::ViewingDistance, u32) {
    let viewing = config
        .get("quality", "viewingDistance")
        .or_else(|| config.get("display", "viewingDistance"))
        .and_then(|s| s.parse().ok())
        .map(assets::ViewingDistance::new)
        .unwrap_or_default();
    // Coverage lanes repeat the entire compute raster and bypass early Z.
    // DLAA and other vendor reconstructions already supply temporal AA.
    if config.get("quality", "Graphics Mode") == Some("Classic")
        || reconstruction != openbve_rhi::Reconstruction::Native
    {
        return (viewing, 1);
    }
    let samples = match config
        .get("quality", "antiAliasingLevel")
        .and_then(|v| v.parse::<u32>().ok())
    {
        Some(2..=3) => 2,
        Some(4..=7) => 4,
        Some(8..) => 8,
        _ => 1,
    };
    (viewing, samples)
}

#[test]
fn classic_graphics_settings_drive_device_and_scene() {
    let config = Config::parse(
        "[display]\nvsync = false\n[quality]\nviewingDistance = 1600\nantiAliasingLevel = 8\nanisotropicFilteringLevel = 8\nanisotropicFilteringMaximum = 4",
    );
    let prefs = device_settings(&config);
    assert!(!prefs.vsync);
    assert_eq!(prefs.anisotropy, 8);
    let (viewing, samples) = scene_settings(&config, openbve_rhi::Reconstruction::Native);
    assert_eq!((viewing.metres(), samples), (1600., 8));
    let defaults = Config::default();
    assert!(device_settings(&defaults).vsync);
    assert_eq!(device_settings(&defaults).anisotropy, 16);
    assert_eq!(
        scene_settings(&defaults, openbve_rhi::Reconstruction::Native)
            .0
            .metres(),
        600.
    );
    assert_eq!(
        scene_settings(&defaults, openbve_rhi::Reconstruction::Native).1,
        1
    );
    let legacy = Config::parse(
        "[display]\nviewingDistance = 40\n[quality]\ninterpolation = AnisotropicFiltering\nanisotropicFilteringLevel = 0",
    );
    assert_eq!(
        scene_settings(&legacy, openbve_rhi::Reconstruction::Native)
            .0
            .metres(),
        200.
    );
    assert_eq!(device_settings(&legacy).anisotropy, 16);
}

#[test]
fn vendor_aa_avoids_stacking_full_raster_passes() {
    use openbve_rhi::Reconstruction::*;
    let config = Config::parse("[quality]\nantiAliasingLevel = 10\nviewingDistance = 3200");
    for mode in [Dlss, Dlaa, DlssRR, DlaaRR, Fsr3, FsrNative] {
        let (distance, lanes) = scene_settings(&config, mode);
        assert_eq!((distance.metres(), lanes), (3200., 1));
    }
    assert_eq!(scene_settings(&config, Native).1, 8);
    for n in [10, 16] {
        let classic = Config::parse(&format!(
            "[quality]\nGraphics Mode = Classic\nantiAliasingLevel = {n}"
        ));
        assert_eq!(scene_settings(&classic, Native).1, 1);
    }
}

fn run<D: AccelerationDevice + desktop::DesktopDevice>(
    device: D,
    backend: Backend,
    opts: Options,
    events_slot: &mut Events,
    customize: bool,
) -> Result<Next> {
    for path in opts.dump_frame.iter().chain(opts.profile_log.iter()) {
        safety::check_capture(path, opts.train.as_deref(), opts.route.as_deref())?;
    }
    let mut opts = opts;
    let info = device.adapter_info();
    let capabilities = device.capabilities();
    let physical = hardware::native(info.hardware, backend);
    let mut hw = hardware::restrict(opts.hw.unwrap_or(physical), backend);
    if opts.hw.is_some() {
        let (_, ring_bytes) = hw.resolve_rebar(capabilities.feature_level, opts.rebar, false);
        hw.rebar_ring_bytes = ring_bytes;
    }
    hardware::activate(hw);
    let mut config = ui::options()?;
    let first_launch = !ui::settings().join("options.cfg").is_file();
    let sampler = device_settings(&config).anisotropy;
    hardware::initial(&mut config, hw)?;
    if first_launch && !opts.explicit_lighting {
        opts.apply_preferences(&config)?;
        #[cfg(windows)]
        if !opts.explicit_temporal
            && opts.temporal()?.vendor()
            && let Err(e) = device.switch_temporal(opts.temporal()?)
        {
            debug::log(
                debug::Level::Warn,
                "rhi",
                format!("Auto-detected temporal mode unavailable: {e}"),
            );
            opts.clear_temporal();
            config.set("quality", "upscaler", "native")?;
        }
    }
    if (!physical.hardware_rt || !hw.hardware_rt) && !opts.explicit_lighting {
        if opts.graphics == Some(cli::Graphics::RayTraced) {
            opts.graphics = Some(cli::Graphics::Enhanced);
        }
        opts.rt = openbve_render::lighting::RtMode::Off;
    }
    crash::context(&format!(
        "{backend:?} {} driver {} {physical:?} effective {hw:?}
route={:?} train={:?}
Settings
{}",
        info.name,
        info.driver,
        opts.route,
        opts.train,
        config.as_str()
    ));
    anyhow::ensure!(
        !opts.require_hardware_gpu || capabilities.adapter == Adapter::Hardware,
        "software GPU rejected"
    );
    eprintln!(
        "backend={backend:?} adapter={:?} gpu={} driver={} validation={} ray_tracing={:?}",
        capabilities.adapter, info.name, info.driver, info.validation, capabilities.ray_tracing
    );
    if opts.gpu_validation && !info.validation {
        eprintln!("Requested {backend:?} validation layer is unavailable");
    }
    if let Some(
        kind @ ("map" | "gradient" | "controls" | "about" | "options1" | "options2" | "options3"
        | "options4" | "start-settings" | "start-signals" | "start-history"),
    ) = opts.preview.as_deref()
    {
        launcher::preview(
            &device,
            backend,
            opts.route.as_deref(),
            opts.train.as_deref(),
            kind,
            opts.dump_frame.as_deref().context("preview output")?,
        )?;
        return Ok(Next::Exit);
    }
    if !opts.probe && opts.route.is_none() && opts.train.is_none() && opts.frames.is_none() {
        hardware::cache_choices(&config, opts.hw);
        return Ok(
            match launcher::run(
                &device,
                backend,
                events(&mut events_slot.window)?,
                customize,
                &mut events_slot.updates,
            )? {
                launcher::Action::Close => Next::Exit,
                launcher::Action::Start(r, t, reverse) => Next::Start(r, t, reverse),
            },
        );
    }
    let cap = hw.texture_budget().min(physical.texture_budget());
    let budget = opts
        .budget
        .filter(|n| *n != 0)
        .map_or(cap, |n| (u64::from(n) << 20).min(cap));
    eprintln!(
        "Texture budget {} MiB of {} MiB",
        budget >> 20,
        info.vram_bytes >> 20
    );
    let start = std::time::Instant::now();
    debug::info(
        "rhi",
        format!(
            "{backend:?} adapter={} driver={} validation={} RT={:?} VRAM={} bytes",
            info.name, info.driver, info.validation, capabilities.ray_tracing, info.vram_bytes
        ),
    );
    if opts.graphics == Some(cli::Graphics::Classic) {
        opts.rt = openbve_render::lighting::RtMode::Off;
    }
    let mut renderer = LitRenderer::new(&device, opts.rt).context("initializing lighting graph")?;
    device.flush_pipeline_cache();
    let pso = device.pipeline_cache_stats();
    let rebar = device.rebar_stats();
    debug::info(
        "rhi",
        format!(
            "lighting graph PSO/shaders {:.2} ms (pso_hits={}, pso_misses={}, pso_invalidations={}, pso_bytes={}, precompiled_shaders={}, disk_shaders={}, source_compiles={})",
            start.elapsed().as_secs_f64() * 1000.,
            pso.pso_hits,
            pso.pso_misses,
            pso.pso_invalidations,
            pso.pso_bytes,
            pso.precompiled_shader_hits,
            pso.disk_shader_hits,
            pso.source_shader_compiles,
        ),
    );
    debug::info(
        "rhi",
        format!(
            "rebar_upload_mode={} requested={} ring={} MiB uploaded={} KiB uploads={} fallbacks={}",
            rebar.mode.as_str(),
            rebar.requested.as_str(),
            rebar.ring_bytes >> 20,
            rebar.uploaded_bytes >> 10,
            rebar.uploads,
            rebar.fallbacks,
        ),
    );
    let classic = opts.graphics == Some(cli::Graphics::Classic);
    if opts.graphics == Some(cli::Graphics::RayTraced)
        && renderer.path() != openbve_render::lighting::LightingPath::Inline
    {
        anyhow::bail!(
            "Ray Traced mode needs hardware ray queries on DX12 or Vulkan. Select Enhanced or Auto."
        );
    }
    let graphics = if classic {
        "Classic"
    } else if renderer.path() == openbve_render::lighting::LightingPath::Inline {
        "Ray Traced"
    } else {
        "Enhanced"
    };
    eprintln!("Graphics mode {graphics}");
    renderer.set_classic(classic)?;
    if opts.probe {
        println!("Lighting graph ready ({:?})", renderer.path());
        return Ok(Next::Exit);
    }
    let temporal = opts.temporal()?;
    let (viewing, samples) = scene_settings(&config, temporal.reconstruction);
    let samples = hardware::coverage(hw, samples, classic);
    renderer.set_coverage_samples(samples)?;
    eprintln!(
        "Viewing distance {} m, coverage samples {samples}",
        viewing.metres()
    );
    let encoding = |key| {
        use openbve_formats::encoding::TextEncoding::*;
        let path = if key == "route" {
            opts.route.as_ref()
        } else {
            opts.train.as_ref()
        };
        if let Some(saved) = path.and_then(|p| config.encoding_for(key == "train", p)) {
            return Some(saved);
        }
        match config.get("encoding", key)? {
            "UTF-8" => Some(Utf8),
            "Shift-JIS" => Some(ShiftJis),
            "Big5" => Some(Big5),
            "GB18030" => Some(Gb18030),
            "EUC-KR" => Some(EucKr),
            "Windows-1252" => Some(Windows1252),
            "UTF-16 LE" => Some(Utf16Le),
            "UTF-16 BE" => Some(Utf16Be),
            _ => None,
        }
    };
    let mut route = match &opts.route {
        Some(path) => read_route(path, encoding("route"), 1)
            .with_context(|| format!("loading route {}", path.display()))?,
        None => demo_route()?,
    };
    // OpenBVE/Game/Game.cs resets each loaded route to emergency
    // without ATS before Route.Change overrides the default.
    if opts.route.is_some() {
        route.settings.change.get_or_insert(1);
    }
    if let Some(pack) = opts
        .route
        .as_deref()
        .and_then(|path| config.signals_for(path))
    {
        route.settings.compatibility_signals = pack.to_owned();
    }
    let route = std::sync::Arc::new(route);
    let mut plugin_warning = None;
    let (train, plugin, consist) = if let Some(folder) = &opts.train {
        let vfs = AssetVfs::new(folder)?;
        let file = |name| vfs.file(Path::new("."), name).map(|file| file.0);
        let mut dat = read_train_dat(&file("train.dat")?, encoding("train"))
            .with_context(|| format!("loading train {}", folder.display()))?;
        // Plugin.cs:307-326. A valid XML train replaces extensions.cfg.
        let xml = file("train.xml")?;
        let mut consist = dat.consist()?;
        let mut supervision = None;
        let mut use_extensions = true;
        if xml.is_file() {
            match consist.apply_train_xml(&xml, dat.cab.car) {
                Ok(device) => {
                    if let Some(position) = consist.driver_view.position {
                        dat.cab.position = position.into();
                    }
                    supervision = device;
                    use_extensions = false;
                }
                Err(error) => {
                    plugin_warning = Some(format!("{}: {error}", xml.display()));
                    consist = dat.consist()?;
                }
            }
        }
        if use_extensions {
            let ext = file("extensions.cfg")?;
            if ext.is_file() {
                consist = read_extensions_cfg(&ext, encoding("train"), &dat)?;
            }
        }
        if opts.reverse_consist {
            consist.reverse(&mut dat);
        }
        let mut train = Train::with_consist(dat, consist.clone(), opts.start_position, 0.)?;
        if let Some(device) = supervision {
            train.configure_supervision(device);
        }
        if let Some(path) = &opts.msts_engine {
            let steam = openbve_formats::train::SteamEquipment::read(path)
                .with_context(|| format!("reading steam equipment {}", path.display()))?;
            train.fit_cylinder_cocks(steam.automatic);
        }
        let plugin = if !opts.no_plugins && (consist.plugin.is_some() || file("ats.cfg")?.is_file())
        {
            if cfg!(windows) {
                Some(safety::Safety::load_configured(
                    folder,
                    train.specification(),
                    consist.plugin.as_deref(),
                    route.settings.change,
                )?)
            } else {
                let message = "Windows ATS plugin unavailable on this platform. Train protection and automatic driving provided by the plugin are disabled.";
                eprintln!("{message}");
                plugin_warning = Some(message.to_owned());
                None
            }
        } else {
            None
        };
        (train, plugin, Some(consist))
    } else {
        (
            Train::new(demo_train()?, opts.start_position, 0.)?,
            None,
            None,
        )
    };
    // Options.cs defaults EnableBveTsHacks to true.
    let compatibility = !config
        .get("simulation", "enablebvetshacks")
        .is_some_and(|v| v.eq_ignore_ascii_case("false"));
    let mut sound = sound::Soundscape::new(opts.train.as_deref())?;
    if let Some(path) = &opts.route {
        sound.load_announcements(&route, path)?;
    }
    sound.report.warnings.extend(plugin_warning);
    if let Some(train) = &consist {
        sound.report.warnings.extend(
            train
                .warnings
                .iter()
                .map(|w| format!("{}:{}  {}", w.path.display(), w.line, w.message)),
        );
    }
    let sound_report = std::sync::Arc::new(sound.report.clone());
    debug::info(
        "ats",
        plugin.as_ref().map_or("IPC inactive".into(), |p| {
            format!("worker connected {}", p.name())
        }),
    );
    if opts.frames.is_none() {
        sound.connect();
    } else {
        debug::info("audio", "headless mixer 48000 Hz stereo, no endpoint");
    }
    let headless = opts.frames.is_some();
    let extent = if headless && opts.dump_frame.is_none() && !opts.debug_hold {
        [96, 54]
    } else {
        opts.capture_size.unwrap_or([640, 360])
    };
    let resolution = shadow_resolution(&config);
    let resolution = if headless && opts.dump_frame.is_none() && !opts.debug_hold {
        64
    } else {
        resolution
    };
    renderer.set_shadow_resolution(resolution)?;
    renderer.set_ray_reconstruction(temporal.ray_reconstruction())?;
    let mut label = format!("{backend:?} {:?} {graphics}", renderer.path());
    if opts.rt == openbve_render::lighting::RtMode::Path {
        label.push_str(" Path");
        eprintln!("Path tracing: 3 diffuse segments, direct sun sampling, glossy rays");
    }
    if temporal.enabled() {
        label.push_str(&format!(
            " {:?} FG:{:?}",
            temporal.reconstruction, temporal.generation
        ));
    }
    // Existing headless journeys start at the requested track coordinate
    // (zero by default). Interactive launches and UI captures start in service.
    let initial =
        if opts.route.is_some() && !opts.explicit_start && (!headless || opts.preview.is_some()) {
            use openbve_formats::route::StopMode;
            route.stations.iter().position(|s| {
                !s.dummy
                    && !matches!(s.stop_mode, StopMode::AllPass | StopMode::PlayerPass)
                    && train.station_stop(s).is_some()
            })
        } else {
            None
        };
    let names = [opts.route.as_ref(), opts.train.as_ref()].map(|p| {
        p.and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    debug::info(
        "sim",
        format!(
            "route={:?} train={:?} graphics={label} viewing={}m samples={samples} shadow={resolution}",
            opts.route,
            opts.train,
            viewing.metres()
        ),
    );
    let mode = if classic {
        "classic"
    } else if opts.rt == openbve_render::lighting::RtMode::Path {
        "pt"
    } else if renderer.path() == openbve_render::lighting::LightingPath::Inline {
        "rt"
    } else {
        "enhanced"
    };
    let mut inspector = scene::inspect::Inspector::new(mode, &config, sampler, samples, resolution);
    let aniso = device_settings(&config).anisotropy;
    if sampler != aniso {
        inspector.settings.render.anisotropy = aniso;
    }
    let display = Graphics {
        inspector,
        presenter: None,
        progress: None,
        renderer,
        device: &device,
        route: route.clone(),
        streaming: Default::default(),
        overlay: Default::default(),
        sources: Sources {
            bc7: false,
            legacy_lighting: route.legacy_object_lighting(compatibility),
            temporal,
            viewing,
            sounds: sound_report,
            ui_scale: ui::ScaleChoice::read(&config),
            live_panel: plugin.is_some(),
            page_target: if !headless { budget / 2 } else { budget },
            budget,
            route: opts.route,
            train: opts.train,
            consist,
        },
        resident: None,
        standby: None,
        extent,
        last_camera: None,
        previous: Vec::new(),
        cab_draws: Vec::new(),
        env_state: Default::default(),
    };
    let mut engine = Engine::new(
        &route,
        train,
        plugin,
        sound,
        Box::new(display),
        extent,
        label,
    );
    // Pause-menu controls describe the running session, including backend fallback.
    config.set(
        "display",
        "Graphics Backend",
        match backend {
            Backend::Vulkan => "Vulkan 1.3",
            Backend::Dx12 => "DirectX 12",
            Backend::Dx11 => "DirectX 11",
        },
    )?;
    if opts.explicit_lighting {
        config.set("quality", "Graphics Mode", graphics)?;
        config.set(
            "quality",
            "Ray Tracing",
            match mode {
                "pt" => "Path",
                "rt" => "On",
                _ => "Off",
            },
        )?;
        config.set("quality", "preset", "Custom")?;
    }
    if opts.explicit_temporal
        || !temporal.enabled()
            && config
                .get("quality", "frameGeneration")
                .is_some_and(|v| v != "off")
        || !temporal.enabled()
            && config
                .get("quality", "upscaler")
                .is_some_and(|v| !matches!(v, "native" | "off"))
    {
        use openbve_rhi::{Generation, Reconstruction as R};
        config.set(
            "quality",
            "upscaler",
            match temporal.reconstruction {
                R::Native => "native",
                R::Fsr3 | R::FsrNative => "fsr3",
                _ => "dlss4",
            },
        )?;
        if matches!(temporal.reconstruction, R::FsrNative | R::Dlaa | R::DlaaRR) {
            config.set("quality", "profile", "nativeAA")?;
        }
        config.set(
            "quality",
            "frameGeneration",
            match temporal.generation {
                Generation::Off => "off",
                Generation::Dlss => "dlss",
                Generation::Fsr3 => "fsr3",
            },
        )?;
        config.set(
            "quality",
            "rayReconstruction",
            if temporal.ray_reconstruction() {
                "true"
            } else {
                "false"
            },
        )?;
    }
    engine.ui.temporal_error = opts.temporal_warning.take();
    engine.preferences(config.clone());
    engine.debug.hold = opts.debug_hold;
    engine.profile_log = opts.profile_log;
    engine.ui.console.disabled = config.get("verbosity", "terminal") == Some("false");
    engine.benchmark = opts.profile_run.map(|(end, kmh)| {
        (
            end,
            (end - opts.start_position).signum() * kmh / 3.6,
            opts.capture_size.unwrap_or([2560, 1440]),
        )
    });
    if let Some(station) = initial {
        engine.jump(station, true)?;
    }
    if opts.frames.is_none() && opts.cab_view.is_none() && opts.profile_run.is_none() {
        engine.initial_view();
    }
    if let Some(z) = opts.cab_offset {
        engine.offset_cab(z);
    }
    if let Some(view) = opts.cab_view {
        engine.set_cab_view(view);
    }
    if let Some(n) = opts.frames {
        engine.headless(
            n,
            opts.hz.unwrap_or(60),
            opts.dump_frame.as_deref(),
            opts.preview.as_deref(),
        )?;
        Ok(Next::Exit)
    } else {
        desktop::run(engine, events(&mut events_slot.window)?, names)
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let test = args.first().is_some_and(|a| a == "--test-crash");
    crash::install(false);
    let result = if test {
        crash::context(&format!(
            "fixture {:?} {:?}",
            env::var("USERPROFILE"),
            env::var("USERNAME")
        ));
        match args.get(1).and_then(|a| a.to_str()) {
            Some("panic") => {
                // Exercise the installed Rust hook using an intentional failed assertion in the executable.
                assert!(!test, "MBVE injected Rust failure");
                Ok(())
            }
            Some("rhi") => Err(anyhow::anyhow!("DXGI_ERROR_DEVICE_HUNG HRESULT 0x887A0006")),
            Some("ats") => Err(anyhow::anyhow!("ATS worker Win32 1114 (0x0000045A)")),
            _ => Err(anyhow::anyhow!("invalid fault type")),
        }
    } else {
        start(args)
    };
    result.inspect_err(crash::fatal)
}
fn start(args: Vec<std::ffi::OsString>) -> Result<()> {
    if args == ["--help"] {
        println!(
            "{MODERNBVE_VERSION_DISPLAY}\nModernBVE [/route=<route file>] [/train=<BVE train folder>] [--backend vulkan|dx12|dx11] [--rt auto|on|off]\n  --simulate-hw-profile <id>  Override the hardware policy for testing.\n  --console  Stream JSON logs and read developer commands on stdin.\n  --log-file <path>  Additional log destination.\n  --log-level trace|debug|info|warn|error\n  --mcp-bridge  Enable token-protected local debug tools.\n  --debug-hold  Keep the headless renderer open for commands.\n  --profile-log <csv>  Record desktop CPU and DX12 GPU frame timings.\n  --cab-offset <metres>  Move the cab camera longitudinally.\n  --profile-run <end-metres> <kmh>  Controlled desktop sweep from --start-position.\n  --cache-dir <path>  Store shader, PSO, and derived caches outside the OS default cache directory.
  --shader-from-source  Bypass precompiled assets/shaders-bin/ and disk shader cache.
  --rebar auto|on|off  Control Resizable BAR / DX12 GPU_UPLOAD linear buffer uploads.
  --msts-engine <steam.eng>  Add cylinder-cock controls from a text SIMISA steam engine to the specified /train. Uses BVE train.dat physics. Does not load .con consists, MSTS models or sounds."
        );
        return Ok(());
    }
    if args == ["--version"] {
        println!(
            "{MODERNBVE_VERSION_DISPLAY} ({}-{})",
            env::consts::ARCH,
            env::consts::OS
        );
        return Ok(());
    }
    let mut event_slot = Events::default();
    let mut next = Options::parse(args)?;
    if next.frames.is_none() && !next.console && !next.probe {
        crash::desktop();
    }
    let _runtime = debug::start(&next, &ui::options()?)?;
    let flags = next.session_flags();
    let mut customize = false;
    loop {
        let mut config = ui::options()?;
        if let Some(hw) = next.hw {
            hardware::sanitize(&mut config, hw)?;
        }
        debug::options(&config);
        next.apply_preferences(&config)?;
        configure_cache(&next, &config);
        let transition = launch(next, &config, &mut event_slot, customize)
            .inspect_err(|e| debug::log(debug::Level::Error, "sim", format!("{e:#}")))?;
        next = flags.session_flags();
        customize = false;
        match transition {
            Next::Exit => {
                shutdown_cache();
                event_slot.updates.finish();
                return Ok(());
            }
            Next::Menu(edit) => customize = edit,
            Next::Start(route, train, reverse) => {
                next.reverse_consist = reverse;
                next.route = Some(route);
                next.train = Some(train);
            }
        }
    }
}

fn configure_cache(opts: &Options, config: &Config) {
    let enabled = config
        .get("cache", "enabled")
        .is_none_or(|v| !v.eq_ignore_ascii_case("false"));
    let max_mib = config
        .get("cache", "maxMib")
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(4096, |v| v.clamp(256, 65_536));
    let portable = config
        .get("cache", "portable")
        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let root = opts.cache_dir.clone().or_else(|| {
        let exe_cache = env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("Cache")));
        exe_cache.filter(|dir| portable || dir.is_dir())
    });
    openbve_rhi::cache::configure(openbve_rhi::cache::CacheConfig {
        root,
        enabled,
        shader_from_source: opts.shader_from_source,
        rebar: opts.rebar,
        shader_bin_dir: None,
        max_mib,
    });
    sync_derived_cache();
    prune_cache_quota("startup");
}

#[cfg(test)]
pub(crate) static CACHE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn sync_derived_cache() {
    openbve_formats::derived_cache::configure_global(openbve_rhi::cache::derived_dir());
}

pub(crate) fn prune_cache_quota(phase: &str) {
    let cfg = openbve_rhi::cache::config();
    if !cfg.enabled {
        return;
    }
    let Some(root) = openbve_rhi::cache::cache_root() else {
        return;
    };
    let max_bytes = cfg.max_mib.saturating_mul(1 << 20);
    if let Ok(report) = openbve_formats::derived_cache::prune_lru(&root, max_bytes)
        && report.evicted_files > 0
    {
        debug::info(
            "cache",
            format!(
                "{phase} LRU prune: evicted {} files ({:.1} MiB), {:.1} -> {:.1} MiB (quota {} MiB)",
                report.evicted_files,
                report.evicted_bytes as f64 / (1024. * 1024.),
                report.before_bytes as f64 / (1024. * 1024.),
                report.after_bytes as f64 / (1024. * 1024.),
                cfg.max_mib,
            ),
        );
    }
}

fn shutdown_cache() {
    let _ = openbve_formats::derived_cache::flush_global();
    prune_cache_quota("shutdown");
}

// A saved device can disappear after undocking or a driver change. A device
// index supplied explicitly on the command line must still fail if unavailable.
fn open_device<D>(
    preference: AdapterPreference,
    saved: Option<u32>,
    open: impl Fn(AdapterPreference) -> openbve_rhi::Result<D>,
) -> openbve_rhi::Result<D> {
    if let Some(index) = saved
        && !matches!(preference, AdapterPreference::HardwareIndex(_))
    {
        match open(AdapterPreference::HardwareIndex(index)) {
            Ok(device) => return Ok(device),
            Err(e) => eprintln!("Saved GPU {index} unavailable ({e}), trying {preference:?}"),
        }
    }
    open(preference)
}

#[test]
fn stale_saved_adapter_recovers_without_ignoring_explicit_gpu() -> Result<()> {
    use openbve_rhi::{AdapterPreference::*, RhiError};
    let open = |preference| match preference {
        HardwareIndex(7) => Err(RhiError::Unavailable("removed".into())),
        other => Ok(other),
    };
    assert_eq!(open_device(Hardware, Some(7), open)?, Hardware);
    assert_eq!(open_device(Auto, Some(0), open)?, HardwareIndex(0));
    assert!(open_device(HardwareIndex(7), Some(0), open).is_err());
    Ok(())
}

fn launch(
    opts: Options,
    config: &Config,
    events_slot: &mut Events,
    customize: bool,
) -> Result<Next> {
    let saved = config
        .get("display", "GPU Adapter")
        .and_then(|s| s.parse().ok());
    let settings = device_settings(config);

    let pref = if let Some(index) = opts.adapter {
        AdapterPreference::HardwareIndex(index)
    } else if opts.require_hardware_gpu || !opts.explicit_backend {
        AdapterPreference::Hardware
    } else {
        AdapterPreference::Auto
    };
    #[cfg(windows)]
    let mut opts = opts;
    #[cfg(windows)]
    if !opts.explicit_temporal && opts.temporal()?.vendor() {
        let mut cfg = config.clone();
        if let Ok(info) = open_device(pref, saved, openbve_rhi::dx12::Dx12Device::identify) {
            let mut hw = info.hardware;
            hw.hardware_rt = info.name.to_ascii_uppercase().contains("RTX");
            let mut hw = hardware::native(hw, Backend::Dx12);
            // This early query only determines vendor support. Query native RT after creation.
            hw.hardware_rt = true;
            hardware::sanitize(&mut cfg, hw)?;
            opts.reload_temporal(&cfg)?;
        }
    }
    #[cfg(windows)]
    let temporal = opts.temporal()?;
    let validate = opts.gpu_validation;
    let vulkan = || {
        use openbve_rhi::vulkan::VulkanDevice;
        open_device(pref, saved, |p| {
            VulkanDevice::new_with_settings(p, validate, settings)
        })
    };
    #[cfg(windows)]
    let dx12 = || {
        let pref = if opts.backend.is_none() && opts.adapter.is_none() {
            AdapterPreference::Hardware
        } else {
            pref
        };
        use openbve_rhi::dx12::Dx12Device;
        open_device(pref, saved, |p| {
            Dx12Device::new_with_settings(p, validate, settings)
        })
    };
    #[cfg(windows)]
    let dx11 = || {
        use openbve_rhi::dx11::Dx11Device;
        open_device(pref, saved, |p| {
            Dx11Device::new_with_settings(p, validate, settings)
        })
    };
    match opts.backend {
        #[cfg(windows)]
        Some(Backend::Dx12) | None => match dx12() {
            Ok(device) => {
                if temporal.vendor()
                    && let Err(e) = openbve_rhi::PresentDevice::switch_temporal(&device, temporal)
                {
                    opts.temporal_warning = Some(temporal_warning(&e));
                    opts.clear_temporal();
                }
                run(device, Backend::Dx12, opts, events_slot, customize)
            }
            Err(error) if !opts.explicit_backend && !opts.explicit_temporal => {
                debug::log(
                    debug::Level::Warn,
                    "rhi",
                    format!("DX12 unavailable ({error}), trying Vulkan then DX11"),
                );
                opts.clear_temporal();
                if temporal.vendor()
                    && let Ok(device) = open_device(pref, saved, |p| {
                        openbve_rhi::dx12::Dx12Device::new_with_settings(p, validate, settings)
                    })
                {
                    return run(device, Backend::Dx12, opts, events_slot, customize);
                }
                match vulkan() {
                    Ok(device) => {
                        return run(device, Backend::Vulkan, opts, events_slot, customize);
                    }
                    Err(e) => debug::log(
                        debug::Level::Warn,
                        "rhi",
                        format!("Vulkan unavailable ({e}), trying DX11"),
                    ),
                }
                run(
                    dx11().context("opening Direct3D 11")?,
                    Backend::Dx11,
                    opts,
                    events_slot,
                    customize,
                )
            }
            Err(e) => Err(e).context("opening Direct3D 12"),
        },
        #[cfg(windows)]
        Some(Backend::Dx11) => run(
            dx11().context("opening Direct3D 11")?,
            Backend::Dx11,
            opts,
            events_slot,
            customize,
        ),
        #[cfg(not(windows))]
        Some(Backend::Dx11 | Backend::Dx12) => anyhow::bail!("Direct3D requires Windows"),
        #[cfg(not(windows))]
        None => run(
            vulkan().context("opening Vulkan")?,
            Backend::Vulkan,
            opts,
            events_slot,
            customize,
        ),
        Some(Backend::Vulkan) => run(
            vulkan().context("opening Vulkan")?,
            Backend::Vulkan,
            opts,
            events_slot,
            customize,
        ),
    }
}
