#![forbid(unsafe_code)]

#[cfg(not(target_pointer_width = "64"))]
compile_error!("The ModernBVE desktop application requires a 64-bit target.");

// In one test process two validation suites would create overlapping
// debug devices on the same Windows adapter. Keep their lifetimes disjoint.
#[cfg(all(test, windows))]
static GPU_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
const MODERNBVE_VERSION_DISPLAY: &str = "ModernBVE v1.14.1.4rs beta 1";
mod assets;
#[cfg(windows)]
mod launcher;
mod overlay;
mod ui;
enum Next {
    Exit,
    Menu(bool),
    Start(std::path::PathBuf, std::path::PathBuf),
}
type Events = Option<winit::event_loop::EventLoop<()>>;
#[cfg(windows)]
fn events(slot: &mut Events) -> Result<&mut winit::event_loop::EventLoop<()>> {
    if slot.is_none() {
        *slot = Some(winit::event_loop::EventLoop::new()?);
    }
    slot.as_mut().context("event loop unavailable")
}
mod cli;
mod desktop;
mod engine;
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

fn demo_route() -> Result<Route> {
    Ok(parse_route(
        &env::current_exe()?.with_file_name("demo").join("route.csv"),
        include_str!("../demo/route.csv"),
        1,
    )?)
}
fn demo_train() -> Result<TrainDat> {
    Ok(parse_train_dat(include_str!("../demo/train.dat"))?)
}

fn run<D: AccelerationDevice + desktop::DesktopDevice>(
    device: D,
    backend: Backend,
    opts: Options,
    events_slot: &mut Events,
    customize: bool,
) -> Result<Next> {
    if let Some(path) = opts.dump_frame.as_deref() {
        safety::check_capture(path, opts.train.as_deref(), opts.route.as_deref())?;
    }
    let info = device.adapter_info();
    let capabilities = device.capabilities();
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
    #[cfg(windows)]
    {
        if matches!(opts.preview.as_deref(), Some("map" | "gradient")) {
            launcher::preview(
                &device,
                opts.route.as_deref().context("preview requires /route")?,
                opts.train.as_deref().context("preview requires /train")?,
                opts.preview.as_deref() == Some("gradient"),
                opts.dump_frame.as_deref().context("preview output")?,
            )?;
            return Ok(Next::Exit);
        }
        if !opts.probe && opts.route.is_none() && opts.train.is_none() && opts.frames.is_none() {
            return Ok(
                match launcher::run(&device, events(events_slot)?, customize)? {
                    launcher::Action::Close => Next::Exit,
                    launcher::Action::Start(r, t) => Next::Start(r, t),
                },
            );
        }
    }
    let budget = opts.budget.filter(|n| *n != 0).map_or_else(
        || openbve_render::default_texture_budget(info.vram_bytes),
        |n| u64::from(n) << 20,
    );
    eprintln!(
        "Texture budget {} MiB of {} MiB",
        budget >> 20,
        info.vram_bytes >> 20
    );
    let mut renderer = LitRenderer::new(&device, opts.rt).context("initializing lighting graph")?;
    if opts.probe {
        println!("Lighting graph ready ({:?})", renderer.path());
        return Ok(Next::Exit);
    }
    let config = ui::options()?;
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
    let route = match &opts.route {
        Some(path) => read_route(path, encoding("route"), 1)
            .with_context(|| format!("loading route {}", path.display()))?,
        None => demo_route()?,
    };
    let route = std::sync::Arc::new(route);
    let (train, plugin, consist) = if let Some(folder) = &opts.train {
        let vfs = AssetVfs::new(folder)?;
        let file = |name| vfs.file(Path::new("."), name).map(|file| file.0);
        let dat = read_train_dat(&file("train.dat")?, encoding("train"))
            .with_context(|| format!("loading train {}", folder.display()))?;
        let ext = file("extensions.cfg")?;
        let consist = if ext.is_file() {
            read_extensions_cfg(&ext, encoding("train"), &dat)?
        } else {
            dat.consist()?
        };
        let train = Train::with_consist(dat, consist.clone(), opts.start_position, 0.)?;
        let plugin = if !opts.no_plugins && file("ats.cfg")?.is_file() {
            Some(safety::Safety::load(folder, train.specification())?)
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
    let sound = sound::Soundscape::new(opts.train.as_deref())?;
    let sound_report = std::sync::Arc::new(sound.report.clone());
    #[cfg(windows)]
    let sound = {
        let mut sound = sound;
        if opts.frames.is_none() {
            sound.connect();
        }
        sound
    };
    let headless = opts.frames.is_some();
    let extent = if headless && opts.dump_frame.is_none() {
        [96, 54]
    } else {
        opts.capture_size.unwrap_or([640, 360])
    };
    let resolution = match config.get("quality", "shadowresolution") {
        Some("Medium") => 1024,
        Some("High") => 2048,
        Some("Ultra") => 4096,
        _ => 512,
    };
    renderer.set_shadow_resolution(if headless { 64 } else { resolution })?;
    let label = format!("{backend:?} {:?}", renderer.path());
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
    let display = Graphics {
        #[cfg(windows)]
        presenter: None,
        #[cfg(windows)]
        progress: None,
        renderer,
        device: &device,
        route: route.clone(),
        streaming: Default::default(),
        overlay: Default::default(),
        sources: Sources {
            sounds: sound_report,
            ui_scale: ui::ScaleChoice::read(&config),
            live_panel: plugin.is_some(),
            budget,
            route: opts.route,
            train: opts.train,
            consist,
        },
        resident: None,
        extent,
        previous: Vec::new(),
        cab_draws: Vec::new(),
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
    if let Some(station) = initial {
        engine.jump(station, true)?;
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
        #[cfg(windows)]
        {
            desktop::run(engine, events(events_slot)?, names)
        }
        #[cfg(not(windows))]
        {
            let _ = (events_slot, customize, names);
            anyhow::bail!("interactive driving requires Windows")
        }
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!(
            "{MODERNBVE_VERSION_DISPLAY} ({}-{})",
            env::consts::ARCH,
            env::consts::OS
        );
        return Ok(());
    }
    let mut event_slot = None;
    let cli = Options::parse(args.clone())?;
    let flags: Vec<_> = args
        .iter()
        .filter(|s| {
            *s == "--gpu-validation" || *s == "--require-hardware-gpu" || *s == "--no-plugins"
        })
        .cloned()
        .collect();
    let mut customize = false;
    let mut next = cli;
    let mut explicit_rt = args.iter().any(|s| s == "--rt");
    loop {
        let graphics = ui::options()?.graphics();
        if next.backend.is_none() && ui::settings().join("options.cfg").exists() {
            next.backend = match graphics.backend.as_str() {
                "Vulkan 1.3" => Some(Backend::Vulkan),
                "DirectX 12" => Some(Backend::Dx12),
                "DirectX 11" => Some(Backend::Dx11),
                _ => None,
            };
        }
        if !explicit_rt {
            next.rt = graphics.ray_tracing.to_ascii_lowercase().parse()?;
        }
        next.budget.get_or_insert(graphics.vram_mib);
        next.adapter = next.adapter.or_else(|| graphics.adapter.parse().ok());
        let transition = launch(next, &mut event_slot, customize)?;
        next = Options::parse(flags.clone())?;
        explicit_rt = false;
        customize = false;
        match transition {
            Next::Exit => return Ok(()),
            Next::Menu(edit) => customize = edit,
            Next::Start(route, train) => {
                next.route = Some(route);
                next.train = Some(train);
            }
        }
    }
}
fn launch(opts: Options, events_slot: &mut Events, customize: bool) -> Result<Next> {
    let pref = if let Some(index) = opts.adapter {
        AdapterPreference::HardwareIndex(index)
    } else if opts.require_hardware_gpu {
        AdapterPreference::Hardware
    } else {
        AdapterPreference::Auto
    };
    let validate = opts.gpu_validation;
    let vulkan = || {
        use openbve_rhi::vulkan::VulkanDevice;
        if validate {
            VulkanDevice::new_with_validation(pref)
        } else {
            VulkanDevice::new(pref)
        }
    };
    #[cfg(windows)]
    let dx12 = || {
        let pref = if opts.backend.is_none() && opts.adapter.is_none() {
            AdapterPreference::Hardware
        } else {
            pref
        };
        use openbve_rhi::dx12::Dx12Device;
        if validate {
            Dx12Device::new_with_validation(pref)
        } else {
            Dx12Device::new(pref)
        }
    };
    #[cfg(windows)]
    let dx11 = || {
        use openbve_rhi::dx11::Dx11Device;
        if validate {
            Dx11Device::new_with_validation(pref)
        } else {
            Dx11Device::new(pref)
        }
    };
    match opts.backend {
        #[cfg(windows)]
        Some(Backend::Dx12) | None => match dx12() {
            Ok(device) => run(device, Backend::Dx12, opts, events_slot, customize),
            Err(error) if opts.backend.is_none() => {
                eprintln!("DX12 unavailable ({error}), trying DX11");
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
