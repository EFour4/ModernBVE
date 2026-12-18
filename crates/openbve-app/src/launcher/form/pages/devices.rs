//! Keep untrusted input DLLs out of the simulator. Version resources can be
//! queried without loading plugin code. Configuration runs only on request.
use super::*;
use std::process::Command;

fn shell(script: &str) -> Command {
    let mut cmd = Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
    cmd
}
pub(super) fn pick() -> Result<Option<String>> {
    let output = if cfg!(windows) {
        shell(
            r#"$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$d=New-Object Windows.Forms.FolderBrowserDialog
$d.ShowNewFolderButton=$false
if($d.ShowDialog() -eq 'OK'){[Console]::Write($d.SelectedPath)}
$d.Dispose()"#,
        )
        .output()?
    } else {
        Command::new("zenity")
            .args(["--file-selection", "--directory"])
            .output()?
    };
    if !output.status.success() && output.stderr.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let s = String::from_utf8(output.stdout)?.trim().to_owned();
    Ok((!s.is_empty()).then_some(s))
}
pub(super) fn launch(key: &str) -> Result<()> {
    if key == "logs" {
        let path = crate::debug::directory()?;
        fs::create_dir_all(&path)?;
        Command::new(if cfg!(windows) {
            "explorer.exe"
        } else {
            "xdg-open"
        })
        .arg(path)
        .spawn()?;
    } else {
        Command::new(if cfg!(windows) {
            "control.exe"
        } else {
            "jstest-gtk"
        })
        .args(cfg!(windows).then_some("joy.cpl"))
        .spawn()?;
    }
    Ok(())
}
struct Plugin {
    file: PathBuf,
    name: String,
    title: String,
    version: String,
    provider: String,
}
#[derive(Default)]
pub(in super::super) struct Devices {
    plugins: Vec<Plugin>,
    pub(in super::super) selected: Option<usize>,
    sdk: crate::ui::TemporalSupport,
    pub(in super::super) scroll: usize,
}
const ENABLED: &str = "enableInputDevicePlugins";
impl Devices {
    pub(in super::super) fn count(&self) -> usize {
        self.plugins.len()
    }
    pub(in super::super) fn discover() -> Self {
        let base = crate::ui::install_dir();
        let mut result = Self {
            sdk: crate::ui::TemporalSupport::detect(&base),
            ..Default::default()
        };
        for path in [
            base.join("InputDevicePlugins"),
            asset().join("InputDevicePlugins"),
        ] {
            for e in fs::read_dir(path).into_iter().flatten().flatten() {
                let file = e.path();
                if !file
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
                {
                    continue;
                }
                let name = e.file_name().to_string_lossy().into_owned();
                if result
                    .plugins
                    .iter()
                    .any(|p| p.name.eq_ignore_ascii_case(&name))
                {
                    continue;
                }
                let info = shell(
                    r#"[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$v=[Diagnostics.FileVersionInfo]::GetVersionInfo($env:MODERNBVE_DLL)
[Console]::WriteLine($v.FileDescription)
[Console]::WriteLine($v.FileVersion)
[Console]::WriteLine($v.CompanyName)"#,
                )
                .env("MODERNBVE_DLL", &file)
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
                let mut lines = info.lines();
                let title = lines
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&name)
                    .to_owned();
                result.plugins.push(Plugin {
                    file,
                    name,
                    title,
                    version: lines.next().unwrap_or_default().into(),
                    provider: lines.next().unwrap_or_default().into(),
                });
            }
        }
        result.plugins.sort_by(|a, b| a.name.cmp(&b.name));
        result
    }
    pub(super) fn supports(&self, k: &str, v: &str, gpu: &str, o: &Options) -> bool {
        let nv = gpu.contains("NVIDIA") || gpu.contains("RTX");
        let dlss = self.sdk.dlss && nv;
        match k {
            "antiAliasingLevel" => !matches!(
                o.get("quality", "upscaler"),
                Some("dlss4" | "dlss" | "dlaa" | "dlss-rr" | "dlaa-rr" | "fsr3" | "fsr3-native")
            ),
            "dlssPreset" => dlss && self.sdk.advanced && v != "cnn",
            "rrPreset" => self.sdk.rr && nv && self.sdk.advanced,
            "rayReconstruction" | "denoiser" if k == "rayReconstruction" || v == "rr" => {
                self.sdk.rr && nv
            }
            "multiplier" => {
                self.sdk.fg
                    && nv
                    && self.sdk.advanced
                    && o.get("quality", "frameGeneration") == Some("dlss")
                    && (matches!(v, "" | "2") || gpu.contains("RTX 50"))
            }
            "reflex" => self.sdk.fg && nv && self.sdk.advanced,
            "frameGeneration" if v == "dlss" => self.sdk.fg && nv,
            "upscaler" if v == "dlss4" => dlss,
            "upscaler" | "frameGeneration" if v == "fsr3" => self.sdk.fsr,
            "profile" | "sharpness" => self.sdk.advanced && (dlss || self.sdk.fsr),
            "Graphics Backend" if !cfg!(windows) && v.starts_with("DirectX") => false,
            _ => true,
        }
    }
    pub(in super::super) fn toggle(&self, o: &mut Options) -> Result<()> {
        if let Some(plugin) = self.selected.and_then(|i| self.plugins.get(i)) {
            o.toggle_input_plugin(&plugin.name)?;
        }
        Ok(())
    }
    pub(in super::super) fn config(&self) -> Result<()> {
        let Some(p) = self.selected.and_then(|i| self.plugins.get(i)) else {
            return Ok(());
        };
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let worker = openbve_plugin_host::worker_for(&std::env::current_exe()?)
            .context("Missing input configuration worker")?;
        let install = worker.parent().context("Missing worker directory")?;
        for dll in [
            "OpenBveApi.dll",
            "OpenTK.dll",
            "LibRender2.dll",
            "TrainManager.dll",
            "RouteManager2.dll",
        ] {
            if install.join(dll).is_file() {
                fs::copy(install.join(dll), root.join(dll))?;
            }
        }
        let exe = root.join("openbve-plugin-worker.exe");
        fs::copy(worker, &exe)?;
        let isolated = root.join("InputDevicePlugins");
        fs::create_dir(&isolated)?;
        let copy = isolated.join(&p.name);
        fs::copy(&p.file, &copy)?;
        let cfg = settings().join("InputDevicePlugins").join(&p.name);
        fs::create_dir_all(&cfg)?;
        let mut cmd = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let out = cmd
            .current_dir(root)
            .arg("--input-config")
            .arg(copy)
            .arg(cfg)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(())
    }
    pub(super) fn draw(&self, w: &mut Widgets, lang: &Language, o: &Options, ui: &mut Ui, r: Rect) {
        let [x, y, width, height] = r;
        let t = |k| term(lang, k);
        group(ui, r, t("devices"), SECTIONS[3].3);
        label(
            ui,
            [x + 9, y + 17, width - 18, 22],
            t("conflict"),
            false,
            INK,
        );
        let left = x + 9;
        let top = y + 42;
        let aw = width - 18;
        ui.rect([left, top, aw, height - 86], WHITE);
        ui.border([left, top, aw, height - 86], EDGE);
        let offsets = [0, 34, 46, 58, 79, 100].map(|p| left + aw * p / 100);
        for (i, key) in ["name", "status", "version", "provider", "file"]
            .iter()
            .enumerate()
        {
            ui.rect(
                [offsets[i] + 1, top + 1, offsets[i + 1] - offsets[i] - 2, 21],
                FACE,
            );
            label(
                ui,
                [offsets[i] + 4, top, offsets[i + 1] - offsets[i] - 6, 22],
                t(key),
                false,
                INK,
            );
        }
        let list = o.recent(ENABLED);
        let enabled = |p: &Plugin| {
            list.iter()
                .any(|f| f.to_string_lossy().eq_ignore_ascii_case(&p.name))
        };
        let count = ((height - 112) / 22).max(1) as usize;
        for (j, (idx, p)) in self
            .plugins
            .iter()
            .enumerate()
            .skip(self.scroll.min(self.plugins.len().saturating_sub(count)))
            .take(count)
            .enumerate()
        {
            let rect = [left + 1, top + 23 + 22 * j as i32, aw - 2, 22];
            let picked = self.selected == Some(idx);
            if picked {
                ui.rect(rect, SELECT);
            }
            for (i, text) in [
                p.title.as_str(),
                t(if enabled(p) { "on" } else { "off" }),
                &p.version,
                &p.provider,
                &p.name,
            ]
            .iter()
            .enumerate()
            {
                label(
                    ui,
                    [offsets[i] + 4, rect[1], offsets[i + 1] - offsets[i] - 6, 22],
                    text,
                    false,
                    if picked { WHITE } else { INK },
                );
            }
            w.hit(rect, Hit::Plugin(idx));
        }
        if self.plugins.is_empty() {
            label(
                ui,
                [left + 8, top + 32, aw - 16, 21],
                t("empty"),
                false,
                EDGE,
            );
        }
        let check_rect = [left, y + height - 37, width - 146, 25];
        let active = self
            .selected
            .and_then(|i| self.plugins.get(i))
            .is_some_and(enabled);
        check(ui, check_rect, t("active"), active, self.selected.is_some());
        if self.selected.is_some() {
            w.hit(check_rect, Hit::EnablePlugin);
        }
        w.button(
            ui,
            [x + width - 116, y + height - 37, 105, 25],
            Hit::ConfigPlugin,
            t("config"),
            active,
        );
    }
}
