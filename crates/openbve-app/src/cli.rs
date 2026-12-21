use anyhow::{Context, Result, bail, ensure};
use openbve_render::lighting::RtMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graphics {
    Classic,
    Enhanced,
    RayTraced,
}

impl Graphics {
    fn parse(name: &str) -> Result<Self> {
        match name.to_ascii_lowercase().as_str() {
            "classic" => Ok(Self::Classic),
            "enhanced" => Ok(Self::Enhanced),
            "ray-traced" | "ray traced" => Ok(Self::RayTraced),
            _ => bail!("--graphics requires classic, enhanced or ray-traced"),
        }
    }
}
use std::{ffi::OsString, path::PathBuf};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_and_graphics_overrides() -> Result<()> {
        let config = openbve_formats::interface::Options::parse(
            "[quality]\nGraphics Mode = Classic\nRay Tracing = On",
        );
        let mut saved = Options::default();
        saved.apply_preferences(&config)?;
        assert_eq!(saved.rt, RtMode::Off);
        for (args, expected) in [
            ("--graphics enhanced", RtMode::Off),
            ("--graphics ray-traced", RtMode::On),
            ("--graphics ray-traced --rt path", RtMode::Path),
            ("--rt on", RtMode::On),
        ] {
            let mut cli = Options::parse(args.split_whitespace().map(OsString::from))?;
            cli.apply_preferences(&config)?;
            assert_eq!(cli.rt, expected);
            assert_ne!(cli.graphics, Some(Graphics::Classic));
        }
        let mut conflict = Options::parse(
            "--graphics classic --rt path"
                .split_whitespace()
                .map(OsString::from),
        )?;
        assert!(conflict.apply_preferences(&config).is_err());
        Ok(())
    }

    #[test]
    fn missing_saved_runtimes_fall_back_without_changing_cli_policy() -> Result<()> {
        let mut opts = Options::parse(
            "--rt path --upscaler dlss4 --ray-reconstruction on --frame-generation dlss"
                .split_whitespace()
                .map(OsString::from),
        )?;
        let available = crate::ui::TemporalSupport {
            dlss: true,
            ..Default::default()
        };
        assert!(opts.temporal()?.ray_reconstruction());
        opts.restrict_saved_temporal(&available);
        let reduced = opts.temporal()?;
        assert_eq!(reduced.reconstruction, openbve_rhi::Reconstruction::Dlss);
        assert_eq!(reduced.generation, openbve_rhi::Generation::Off);
        opts.restrict_saved_temporal(&Default::default());
        assert!(!opts.temporal()?.enabled());
        Ok(())
    }

    #[test]
    fn ray_reconstruction_modes_are_explicit() -> Result<()> {
        let args = |s: &str| Options::parse(s.split_whitespace().map(OsString::from));
        let opts = args("--rt path --ray-reconstruction on")?;
        assert_eq!(opts.rt, RtMode::Path);
        assert_eq!(
            opts.session_flags().temporal()?.reconstruction,
            openbve_rhi::Reconstruction::DlaaRR
        );
        assert_eq!(
            args("--upscaler dlss4 --ray-reconstruction on")?
                .temporal()?
                .reconstruction,
            openbve_rhi::Reconstruction::DlssRR
        );
        assert!(
            !args("--upscaler dlss-rr --ray-reconstruction off")?
                .temporal()?
                .ray_reconstruction()
        );
        assert!(
            args("--upscaler fsr3 --ray-reconstruction on")?
                .temporal()
                .is_err()
        );
        assert!(
            args("--rt off --ray-reconstruction on")?
                .apply_preferences(&Default::default())
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn command_line_preserves_paths_and_accepts_drive_colons() -> Result<()> {
        // CommandLine.ParseArguments splits on the first '=', trims, folds keys only.
        for separator in ['=', ':'] {
            let opts = Options::parse(
                [
                    format!(r" /RoUtE {separator} C:\Rail way\A=B.csv "),
                    format!(r"/Train{separator}D:\Train Set"),
                    "--backend".into(),
                    "dx11".into(),
                    "--rt".into(),
                    "on".into(),
                    "--headless-frames".into(),
                    "40".into(),
                ]
                .map(OsString::from),
            )?;
            assert_eq!(opts.route, Some(PathBuf::from(r"C:\Rail way\A=B.csv")));
            assert_eq!(opts.train, Some(PathBuf::from(r"D:\Train Set")));
            assert_eq!(opts.backend, Some(Backend::Dx11));
            assert_eq!(opts.rt, RtMode::On);
            assert_eq!(opts.frames, Some(40));
        }
        Ok(())
    }

    #[test]
    fn steam_metadata_requires_explicit_train_and_does_not_leak_to_next_session() -> Result<()> {
        for args in [
            vec!["--msts-engine", "steam.eng"],
            vec!["/train=train", "--msts-engine", "steam.con"],
        ] {
            assert!(Options::parse(args.into_iter().map(OsString::from)).is_err());
        }
        let o = Options::parse(
            [
                "--msts-engine",
                "Steam engines/Driver.ENG",
                "/train=BVE train",
            ]
            .map(OsString::from),
        )?;
        assert_eq!(
            o.msts_engine,
            Some(PathBuf::from("Steam engines/Driver.ENG"))
        );
        assert!(o.session_flags().msts_engine.is_none());
        Ok(())
    }
    #[test]
    fn desktop_profile_preserves_paths_and_never_enables_validation() -> Result<()> {
        let args = [
            "/route=Line.csv",
            "--start-position",
            "775",
            "--profile-run",
            "7625",
            "130",
            "--profile-log",
            "test run.csv",
            "--capture-size",
            "2560",
            "1440",
        ];
        let options = Options::parse(args.map(OsString::from))?;
        assert!(!options.gpu_validation);
        assert!(options.frames.is_none());
        assert_eq!(options.profile_run, Some((7625., 130.)));
        assert_eq!(options.profile_log, Some("test run.csv".into()));
        assert!(Options::parse(["--profile-log", "settings.cfg"].map(OsString::from)).is_err());
        Ok(())
    }

    #[test]
    fn gpu_flags_and_dump_select_a_single_headless_frame() -> Result<()> {
        let opts = Options::parse(
            [
                "--require-hardware-gpu",
                "--gpu-validation",
                "--dump-frame",
                "frame 1.png",
            ]
            .map(OsString::from),
        )?;
        assert!(opts.gpu_validation && opts.require_hardware_gpu);
        assert_eq!(opts.dump_frame, Some(PathBuf::from("frame 1.png")));
        assert_eq!(opts.frames, Some(1));
        Ok(())
    }

    #[test]
    fn launcher_transitions_keep_explicit_graphics_flags() -> Result<()> {
        let backend_only = Options::parse(["--backend", "dx11"].map(OsString::from))?;
        assert!(!backend_only.probe);
        assert_eq!(backend_only.backend, Some(Backend::Dx11));
        assert!(Options::parse(["--rt", "off"].map(OsString::from))?.probe);
        let cli = Options::parse(
            [
                "--backend",
                "dx12",
                "--rt",
                "auto",
                "--gpu-adapter",
                "2",
                "--vram-budget",
                "0",
                "--no-plugins",
                "--require-hardware-gpu",
                "--gpu-validation",
            ]
            .map(OsString::from),
        )?;
        assert!(!cli.probe);
        let mut next = cli.session_flags();
        next.apply_preferences(&openbve_formats::interface::Options::parse(
            "[display]\nGraphics Backend = Vulkan 1.3\n[quality]\nRay Tracing = Off\nVRAM Budget = 4096",
        ))?;
        assert_eq!(next.backend, Some(Backend::Dx12));
        assert_eq!(next.rt, RtMode::Auto);
        assert_eq!(next.adapter, Some(2));
        assert_eq!(next.budget, Some(0));
        assert!(next.no_plugins && next.require_hardware_gpu && next.gpu_validation);
        assert!(!next.probe);
        Ok(())
    }

    #[test]
    fn unrelated_saved_preferences_do_not_force_vulkan() -> Result<()> {
        use openbve_formats::interface::Options as Config;
        let mut current = Options::default();
        let flags = current.session_flags();
        current.apply_preferences(&Config::parse("[language]\ncode = zh-HK"))?;
        assert_eq!(current.backend, None);
        let mut next = flags.session_flags();
        next.apply_preferences(&Config::parse(
            "[display]\nGraphics Backend = Vulkan 1.3\n[quality]\nRay Tracing = Off\nVRAM Budget = 1024",
        ))?;
        assert_eq!(next.backend, Some(Backend::Vulkan));
        assert_eq!(next.rt, RtMode::Off);
        assert_eq!(next.budget, Some(1024));
        Ok(())
    }

    #[test]
    fn cache_and_rebar_cli_flags_parse_and_persist_in_session_flags() -> Result<()> {
        let opts = Options::parse(
            [
                "--cache-dir",
                r"D:\Custom Cache",
                "--shader-from-source",
                "--rebar",
                "off",
            ]
            .map(OsString::from),
        )?;
        assert_eq!(opts.cache_dir, Some(PathBuf::from(r"D:\Custom Cache")));
        assert!(opts.shader_from_source);
        assert_eq!(opts.rebar, openbve_rhi::RebarMode::Off);
        let retained = opts.session_flags();
        assert_eq!(retained.cache_dir, opts.cache_dir);
        assert!(retained.shader_from_source);
        assert_eq!(retained.rebar, openbve_rhi::RebarMode::Off);
        assert!(Options::parse(["--rebar", "bogus"].map(OsString::from)).is_err());
        Ok(())
    }

    #[test]
    fn rejects_invalid_launches() {
        for args in [
            "--capture-size 0 0 --dump-frame a.png",
            "--capture-size 8192 8192 --dump-frame a.png",
            "--cab-view NaN 0 1",
            "--backend gl",
            "--start-position NaN",
            "--dump-frame",
            "--dump-frame --gpu-validation",
            "--headless-frames -1",
            "--headless-frames 0",
            "/train:",
            "/route=",
            "--rt nope",
            "--backend",
            "--version --rt off",
            "--headless-hz 0",
        ] {
            assert!(
                Options::parse(args.split_whitespace().map(OsString::from)).is_err(),
                "{args}"
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Vulkan,
    Dx11,
    Dx12,
}

#[derive(Default)]
pub struct Options {
    pub hw: Option<openbve_rhi::HardwareCapabilities>,
    pub explicit_backend: bool,
    pub explicit_lighting: bool,
    pub explicit_temporal: bool,
    pub log_file: Option<PathBuf>,
    pub log_level: Option<crate::debug::Level>,
    pub console: bool,
    pub bridge: bool,
    pub debug_hold: bool,
    pub profile_log: Option<PathBuf>,
    pub profile_run: Option<(f64, f64)>,
    pub capture_size: Option<[u32; 2]>,
    pub cab_offset: Option<f64>,
    pub cab_view: Option<[f64; 3]>,
    pub route: Option<PathBuf>,
    pub adapter: Option<u32>,
    pub budget: Option<u32>,
    pub preview: Option<String>,
    pub explicit_start: bool,
    pub train: Option<PathBuf>,
    pub msts_engine: Option<PathBuf>,
    pub backend: Option<Backend>,
    pub rt: RtMode,
    pub graphics: Option<Graphics>,
    pub upscale: Option<String>,
    pub generation: Option<String>,
    tuning: openbve_rhi::TemporalTuning,
    rr: Option<bool>,
    explicit_rt: bool,
    pub frames: Option<u64>,
    pub hz: Option<u32>,
    pub probe: bool,
    pub require_hardware_gpu: bool,
    pub gpu_validation: bool,
    pub temporal_warning: Option<String>,
    pub reverse_consist: bool,
    pub no_plugins: bool,
    pub start_position: f64,
    pub dump_frame: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub shader_from_source: bool,
    pub rebar: openbve_rhi::RebarMode,
    explicit_rebar: bool,
}

impl Options {
    pub fn live(config: &crate::Config) -> Result<Self> {
        let mut settings = Self {
            route: Some(PathBuf::new()),
            ..Default::default()
        };
        settings.apply_preferences(config)?;
        Ok(settings)
    }
    /// Retain process-wide command line overrides across Start and Exit to menu.
    /// Read the launcher preferences again for each transition.
    pub fn session_flags(&self) -> Self {
        Self {
            hw: self.hw,
            explicit_backend: self.explicit_backend,
            explicit_lighting: self.explicit_lighting,
            explicit_temporal: self.explicit_temporal,
            bridge: self.bridge,
            console: self.console,
            profile_log: self.profile_log.clone(),
            backend: self.backend,
            rt: self.rt,
            graphics: self.graphics,
            explicit_rt: self.explicit_rt,
            upscale: self.upscale.clone(),
            generation: self.generation.clone(),
            rr: self.rr,
            adapter: self.adapter,
            budget: self.budget,
            gpu_validation: self.gpu_validation,
            require_hardware_gpu: self.require_hardware_gpu,
            no_plugins: self.no_plugins,
            cache_dir: self.cache_dir.clone(),
            shader_from_source: self.shader_from_source,
            rebar: self.rebar,
            explicit_rebar: self.explicit_rebar,
            ..Self::default()
        }
    }

    #[cfg(windows)]
    pub fn clear_temporal(&mut self) {
        self.upscale = None;
        self.generation = None;
        self.rr = None;
        self.tuning = Default::default();
    }
    #[cfg(windows)]
    pub fn reload_temporal(&mut self, config: &crate::Config) -> Result<()> {
        self.clear_temporal();
        self.apply_preferences(config)
    }
    pub fn apply_preferences(
        &mut self,
        config: &openbve_formats::interface::Options,
    ) -> Result<()> {
        if self.backend.is_none() {
            self.backend = match config.get("display", "Graphics Backend") {
                Some("Vulkan 1.3") => Some(Backend::Vulkan),
                Some("DirectX 12") if cfg!(windows) => Some(Backend::Dx12),
                Some("DirectX 11") if cfg!(windows) => Some(Backend::Dx11),
                _ => None,
            };
        }
        let graphics = config.graphics();
        if !self.explicit_rt && self.graphics.is_none() {
            self.graphics = config
                .get("quality", "Graphics Mode")
                .and_then(|s| Graphics::parse(s).ok());
        }
        if !self.explicit_rt {
            self.rt = match self.graphics {
                Some(Graphics::Classic | Graphics::Enhanced) => RtMode::Off,
                Some(Graphics::RayTraced) if graphics.ray_tracing.eq_ignore_ascii_case("path") => {
                    RtMode::Path
                }
                Some(Graphics::RayTraced) => RtMode::On,
                None => graphics.ray_tracing.to_ascii_lowercase().parse()?,
            };
        }
        ensure!(
            !matches!(
                (self.graphics, self.rt),
                (
                    Some(Graphics::Classic | Graphics::Enhanced),
                    RtMode::On | RtMode::Path | RtMode::Auto
                ) | (Some(Graphics::RayTraced), RtMode::Off)
            ),
            "conflicting --graphics and --rt settings"
        );
        self.budget.get_or_insert(graphics.vram_mib);
        if !self.explicit_rebar
            && let Some(raw) = config.get("quality", "rebar")
            && let Ok(parsed) = raw.parse()
        {
            self.rebar = parsed;
        }
        // A saved DX12 preference must not block screenshots, probes,
        // another backend, or opening the launcher to change the setting.
        let portable = self.backend != Some(Backend::Dx11)
            && config.get("quality", "upscaler") == Some("fsr3");
        if (portable || cfg!(windows) && matches!(self.backend, None | Some(Backend::Dx12)))
            && (self.frames.is_none() || portable)
            && !self.probe
            && (self.route.is_some() || self.train.is_some())
            && self.upscale.is_none()
            && self.rr.is_none()
            && self.generation.is_none()
        {
            self.upscale = config.get("quality", "upscaler").map(str::to_owned);
            self.generation = config.get("quality", "frameGeneration").map(str::to_owned);
            if !cfg!(windows) || self.backend == Some(Backend::Vulkan) {
                self.generation = None;
            }
            let quality = |key| config.get("quality", key).unwrap_or_default();
            self.tuning = openbve_rhi::TemporalTuning {
                profile: match quality("profile") {
                    "performance" => 1,
                    "balanced" => 2,
                    "ultraPerformance" => 4,
                    "ultraQuality" => 5,
                    _ => 3,
                },
                preset: match quality("dlssPreset") {
                    "J" => 10,
                    "K" => 11,
                    _ => 0,
                },
                rr_preset: match quality("rrPreset") {
                    "D" => 4,
                    "E" => 5,
                    "F" => 6,
                    _ => 0,
                },
                sharpness: (quality("sharpness")
                    .parse::<f32>()
                    .unwrap_or_default()
                    .clamp(0., 1.)
                    * 100.)
                    .round() as u8,
                multiplier: quality("multiplier").parse::<u8>().unwrap_or(2).clamp(2, 4),
                reflex: match quality("reflex") {
                    "on" => 1,
                    "boost" => 2,
                    _ => 0,
                },
            };
            if quality("profile") == "nativeAA" {
                match self.upscale.as_deref() {
                    Some("dlss4" | "dlss") => self.upscale = Some("dlaa".into()),
                    Some("fsr3") => self.upscale = Some("fsr3-native".into()),
                    _ => {}
                }
            }
            if quality("rayReconstruction") == "true"
                && self.rt != RtMode::Off
                && matches!(self.upscale.as_deref(), Some("dlaa" | "dlss4" | "dlss"))
            {
                self.rr = Some(true);
            }
            if openbve_rhi::TemporalOptions::parse(
                self.upscale.as_deref().unwrap_or("native"),
                self.generation.as_deref().unwrap_or("off"),
            )
            .is_err()
            {
                crate::debug::log(
                    crate::debug::Level::Warn,
                    "rhi",
                    "Incompatible saved upscaler and frame generator. Disabling frame generation.",
                );
                self.generation = None;
            }
            self.restrict_saved_temporal(&crate::ui::TemporalSupport::detect(
                &crate::ui::install_dir(),
            ));
        }
        let temporal = self.temporal()?;
        if temporal.ray_reconstruction() {
            ensure!(
                self.rt != RtMode::Off,
                "Ray Reconstruction requires --rt on or --rt path"
            );
        }
        ensure!(
            !temporal.compute_upscale() || self.backend != Some(Backend::Dx11),
            "FSR requires Vulkan or DirectX 12"
        );
        if temporal.vendor() {
            ensure!(
                cfg!(windows) && matches!(self.backend, None | Some(Backend::Dx12)),
                "temporal SDKs require Windows DX12"
            );
            ensure!(
                self.frames.is_none() && !self.probe,
                "vendor features require a driving window"
            );
            self.backend = Some(Backend::Dx12);
        }
        Ok(())
    }

    pub fn restrict_saved_temporal(&mut self, sdk: &crate::ui::TemporalSupport) {
        let previous = (self.upscale.clone(), self.generation.clone(), self.rr);
        if self.rt == RtMode::Off || !sdk.rr {
            self.rr = None;
            match self.upscale.as_deref() {
                Some("dlss-rr") => self.upscale = Some("dlss4".into()),
                Some("dlaa-rr") => self.upscale = Some("dlaa".into()),
                _ => {}
            }
        }
        match self.upscale.as_deref() {
            Some("dlss4" | "dlss" | "dlaa" | "dlss-rr" | "dlaa-rr") if !sdk.dlss => {
                self.upscale = None;
                self.rr = None;
            }
            Some("fsr3" | "fsr3-native") if self.backend == Some(Backend::Dx11) => {
                self.upscale = None
            }
            _ => {}
        }
        if matches!(self.generation.as_deref(),Some("dlss") if !sdk.fg)
            || matches!(self.generation.as_deref(),Some("fsr3") if !sdk.fsr)
        {
            self.generation = None;
        }
        if previous.0 != self.upscale || previous.1 != self.generation || previous.2 != self.rr {
            crate::debug::log(
                crate::debug::Level::Warn,
                "rhi",
                format!(
                    "Saved temporal settings {previous:?} unavailable for this installation or lighting mode. Using {:?}",
                    self.temporal()
                ),
            );
        }
    }

    pub fn temporal(&self) -> Result<openbve_rhi::TemporalOptions> {
        let mut options = openbve_rhi::TemporalOptions::parse(
            self.upscale.as_deref().unwrap_or("native"),
            self.generation.as_deref().unwrap_or("off"),
        )?;
        if let Some(on) = self.rr {
            use openbve_rhi::Reconstruction::*;
            options.reconstruction = match (on, options.reconstruction) {
                (true, Native | Dlaa) => DlaaRR,
                (true, Dlss) => DlssRR,
                (true, Fsr3 | FsrNative) => {
                    anyhow::bail!("Ray Reconstruction requires NVIDIA DLSS or DLAA")
                }
                (false, DlaaRR) => Dlaa,
                (false, DlssRR) => Dlss,
                (_, mode) => mode,
            };
            ensure!(
                !options.ray_reconstruction()
                    || options.generation != openbve_rhi::Generation::Fsr3,
                "Ray Reconstruction cannot use FSR frame generation"
            );
        }
        if options.enabled() {
            options.tuning = self.tuning;
        }
        Ok(options)
    }

    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self> {
        let mut out = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let flag = arg.to_str().context("invalid command-line text")?;
            let mut value = || {
                args.next()
                    .and_then(|a| a.into_string().ok())
                    .with_context(|| format!("missing value for {flag}"))
            };
            out.explicit_backend |= flag == "--backend";
            out.explicit_lighting |= matches!(flag, "--rt" | "--graphics");
            out.explicit_temporal |= matches!(
                flag,
                "--upscaler" | "--ray-reconstruction" | "--frame-generation"
            );
            match flag {
                "--simulate-hw-profile" => {
                    out.hw = Some(
                        openbve_rhi::HardwareCapabilities::simulated(&value()?)
                            .context("unknown hardware profile")?,
                    )
                }
                "--cache-dir" => out.cache_dir = Some(PathBuf::from(value()?)),
                "--shader-from-source" => out.shader_from_source = true,
                "--rebar" => {
                    out.rebar = value()?
                        .parse()
                        .map_err(|msg: &str| anyhow::anyhow!("{msg}"))?;
                    out.explicit_rebar = true;
                }
                "--msts-engine" => {
                    let path = PathBuf::from(value()?);
                    ensure!(
                        path.extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("eng")),
                        "--msts-engine requires a text SIMISA steam .eng file"
                    );
                    out.msts_engine = Some(path);
                }
                "--upscaler" => out.upscale = Some(value()?),
                "--ray-reconstruction" => {
                    out.rr = Some(match value()?.as_str() {
                        "on" => true,
                        "off" => false,
                        _ => anyhow::bail!("--ray-reconstruction requires on or off"),
                    })
                }
                "--frame-generation" => out.generation = Some(value()?),
                "--console" => out.console = true,
                "--mcp-bridge" => out.bridge = true,
                "--debug-hold" => out.debug_hold = true,
                "--log-level" => out.log_level = Some(value()?.parse()?),
                "--log-file" => out.log_file = Some(value()?.into()),
                "--profile-log" => out.profile_log = Some(value()?.into()),
                "--profile-run" => out.profile_run = Some((value()?.parse()?, value()?.parse()?)),
                "--capture-size" => {
                    let (w, h) = (value()?.parse::<u32>()?, value()?.parse::<u32>()?);
                    ensure!(
                        (320..=8192).contains(&w)
                            && (180..=8192).contains(&h)
                            && w * h <= 16_777_216,
                        "invalid capture dimensions"
                    );
                    out.capture_size = Some([w, h]);
                }
                "--cab-offset" => {
                    let metres = value()?.parse::<f64>()?;
                    ensure!(
                        (-5.0..=5.).contains(&metres),
                        "expected longitudinal cab offset in metres"
                    );
                    out.cab_offset = Some(metres);
                }
                "--cab-view" => {
                    let [yaw, pitch, zoom] = [
                        value()?.parse::<f64>()?,
                        value()?.parse::<f64>()?,
                        value()?.parse::<f64>()?,
                    ];
                    ensure!(
                        (-180.0..=180.).contains(&yaw)
                            && (-80.0..=80.).contains(&pitch)
                            && (0.65..=5.).contains(&zoom),
                        "expected yaw, downward pitch in degrees and zoom (0.65 to 5)"
                    );
                    out.cab_view = Some([yaw, pitch, zoom]);
                }
                "--require-hardware-gpu" => out.require_hardware_gpu = true,
                "--gpu-validation" => out.gpu_validation = true,
                "--gpu-adapter" => {
                    out.adapter = Some(value()?.parse().context("expected hardware GPU index")?)
                }
                "--vram-budget" => {
                    out.budget = Some(value()?.parse().context("expected texture budget in MiB")?)
                }
                "--preview" => {
                    let mode = value()?;
                    ensure!(
                        matches!(
                            mode.as_str(),
                            "map"
                                | "switches"
                                | "hold"
                                | "controls"
                                | "about"
                                | "gradient"
                                | "hud"
                                | "live-options"
                                | "timetable"
                                | "jump"
                                | "departure"
                                | "hmi"
                                | "motion"
                                | "exterior"
                                | "carriage"
                                | "saloon"
                                | "drm"
                                | "broadside"
                                | "door-detail"
                                | "stickers"
                                | "options1"
                                | "options2"
                                | "options3"
                                | "options4"
                                | "start-settings"
                                | "start-signals"
                                | "start-history"
                                | "return-cab"
                                | "ats"
                                | "instruments"
                                | "route-info"
                        ),
                        "expected map, switches, hold, controls, about, gradient, hud, timetable, jump, hmi, motion, departure, exterior, carriage, saloon, drm, broadside, door-detail, return-cab, ats, instruments or route-info"
                    );
                    out.preview = Some(mode);
                }
                "--no-plugins" => out.no_plugins = true,
                "--start-position" => {
                    out.explicit_start = true;
                    out.start_position = value()?
                        .parse()
                        .context("expected --start-position in metres")?;
                    ensure!(
                        out.start_position.is_finite(),
                        "non-finite --start-position"
                    );
                }
                "--dump-frame" => {
                    let file = value()?;
                    ensure!(
                        !file.is_empty() && !file.starts_with("--"),
                        "expected a PNG path after --dump-frame"
                    );
                    out.dump_frame = Some(file.into());
                }
                "--backend" => {
                    out.backend = Some(match value()?.as_str() {
                        "dx11" => Backend::Dx11,
                        "dx12" => Backend::Dx12,
                        "vulkan" => Backend::Vulkan,
                        _ => bail!("--backend requires vulkan, dx12 or dx11"),
                    })
                }
                "--graphics" => out.graphics = Some(Graphics::parse(&value()?)?),
                "--rt" => {
                    out.rt = value()?.parse()?;
                    out.explicit_rt = true;
                }
                "--headless-frames" => {
                    let n = value()?.parse().context("invalid --headless-frames")?;
                    ensure!(n > 0, "--headless-frames must be positive");
                    out.frames = Some(n);
                }
                "--headless-hz" => {
                    let hz = value()?.parse().context("invalid --headless-hz")?;
                    ensure!((1..=240).contains(&hz), "--headless-hz must be 1..240");
                    out.hz = Some(hz);
                }
                _ => {
                    let (key, path) = flag
                        .split_once(['=', ':'])
                        .with_context(|| format!("unknown argument {flag}"))?;
                    let path = path.trim();
                    ensure!(!path.is_empty(), "missing path for {key}");
                    match key.trim().to_ascii_lowercase().as_str() {
                        "/train" => out.train = Some(path.into()),
                        "/route" => out.route = Some(path.into()),
                        _ => bail!("unknown argument {key}"),
                    }
                }
            }
        }
        ensure!(
            out.msts_engine.is_none() || out.train.is_some(),
            "--msts-engine requires /train=<BVE train folder> (cylinder-cock metadata only)"
        );
        if out.debug_hold {
            ensure!(
                out.bridge || out.console || std::env::var("OPENBVE_CONSOLE").as_deref() == Ok("1"),
                "--debug-hold requires a debug input"
            );
            out.frames.get_or_insert(1);
        }
        if let Some(path) = &out.profile_log {
            ensure!(
                out.frames.is_none()
                    && out.dump_frame.is_none()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv")),
                "--profile-log requires a desktop session and a .csv output"
            );
        }
        if let Some((end, kmh)) = out.profile_run {
            ensure!(
                out.profile_log.is_some()
                    && out.explicit_start
                    && out.route.is_some()
                    && out.frames.is_none()
                    && out.dump_frame.is_none()
                    && end.is_finite()
                    && end != out.start_position
                    && (1.0..=200.).contains(&kmh),
                "--profile-run END_METRES KMH requires a desktop route, --start-position, --profile-log and speed 1 to 200 km/h"
            );
        }
        ensure!(
            out.hz.is_none() || out.frames.is_some(),
            "--headless-hz requires --headless-frames"
        );
        ensure!(
            out.preview.is_none() || out.dump_frame.is_some(),
            "--preview requires --dump-frame"
        );
        ensure!(
            out.capture_size.is_none()
                || out.dump_frame.is_some()
                || out.profile_run.is_some()
                || out.debug_hold,
            "--capture-size requires --dump-frame or --profile-run"
        );
        ensure!(
            out.capture_size.is_none()
                || !matches!(
                    out.preview.as_deref(),
                    Some(
                        "map"
                            | "gradient"
                            | "controls"
                            | "about"
                            | "options1"
                            | "options2"
                            | "options3"
                            | "options4"
                            | "start-settings"
                            | "start-signals"
                            | "start-history"
                    )
                ),
            "launcher previews have a fixed layout"
        );
        if out.dump_frame.is_some() {
            out.frames.get_or_insert(1);
        }
        out.probe = out.explicit_rt
            && out.upscale.is_none()
            && out.rr.is_none()
            && out.generation.is_none()
            && out.route.is_none()
            && out.train.is_none()
            && out.frames.is_none()
            && out.backend.is_none();
        Ok(out)
    }
}
