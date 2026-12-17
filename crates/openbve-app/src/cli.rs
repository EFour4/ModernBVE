use anyhow::{Context, Result, bail, ensure};
use openbve_render::lighting::RtMode;
use std::{ffi::OsString, path::PathBuf};

#[cfg(test)]
mod tests {
    use super::*;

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
    pub capture_size: Option<[u32; 2]>,
    pub cab_view: Option<[f64; 3]>,
    pub route: Option<PathBuf>,
    pub adapter: Option<u32>,
    pub budget: Option<u32>,
    pub preview: Option<String>,
    pub explicit_start: bool,
    pub train: Option<PathBuf>,
    pub backend: Option<Backend>,
    pub rt: RtMode,
    pub frames: Option<u64>,
    pub hz: Option<u32>,
    pub probe: bool,
    pub require_hardware_gpu: bool,
    pub gpu_validation: bool,
    pub no_plugins: bool,
    pub start_position: f64,
    pub dump_frame: Option<PathBuf>,
}

impl Options {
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
            match flag {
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
                            "map" | "gradient" | "hud" | "timetable" | "jump" | "departure" | "hmi"
                        ),
                        "expected map, gradient, hud, timetable, jump, hmi or departure"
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
                "--rt" => {
                    out.rt = value()?.parse()?;
                    out.probe = true;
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
            out.hz.is_none() || out.frames.is_some(),
            "--headless-hz requires --headless-frames"
        );
        ensure!(
            out.preview.is_none() || out.dump_frame.is_some(),
            "--preview requires --dump-frame"
        );
        ensure!(
            out.capture_size.is_none() || out.dump_frame.is_some(),
            "--capture-size requires --dump-frame"
        );
        ensure!(
            out.capture_size.is_none()
                || !matches!(out.preview.as_deref(), Some("map" | "gradient")),
            "launcher previews have a fixed layout"
        );
        if out.dump_frame.is_some() {
            out.frames.get_or_insert(1);
        }
        out.probe &= out.route.is_none()
            && out.train.is_none()
            && out.frames.is_none()
            && out.backend.is_none();
        Ok(out)
    }
}
