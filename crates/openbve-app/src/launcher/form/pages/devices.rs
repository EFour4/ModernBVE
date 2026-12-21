//! Keep untrusted input DLLs out of the simulator. Version resources are
//! queried directly from PE headers without loading plugin code.
//! Configuration and native Explorer pickers run off the UI thread.
use super::*;
use std::process::Command;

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
    pub(in super::super) scroll: usize,
}

const ENABLED: &str = "enableInputDevicePlugins";

fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(custom) = std::env::var_os("OPENBVE_INPUT_PLUGINS").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(custom));
    }
    let base = crate::ui::install_dir();
    dirs.push(base.join("InputDevicePlugins"));
    dirs.push(base.join("Data").join("InputDevicePlugins"));
    dirs.push(asset().join("InputDevicePlugins"));
    dirs.push(settings().join("InputDevicePlugins"));
    if let Some(cfg) = crate::ui::user_config() {
        dirs.push(cfg.join("openBVE").join("InputDevicePlugins"));
        dirs.push(cfg.join("openBVE").join("Data").join("InputDevicePlugins"));
    }
    #[cfg(windows)]
    for key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(root) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            let openbve = PathBuf::from(root).join("openBVE");
            dirs.push(openbve.join("Data").join("InputDevicePlugins"));
            dirs.push(openbve.join("InputDevicePlugins"));
        }
    }
    dirs
}

fn scan_dir(dir: &Path, plugins: &mut Vec<Plugin>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.path();
        if !file
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
        {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        if plugins.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let meta = openbve_rhi::desktop::pe_version_info(&file).unwrap_or_default();
        let title = if meta.description.is_empty() {
            name.clone()
        } else {
            meta.description
        };
        // OpenBVE formMain.Options.cs:157 displays AssemblyCopyright in the Provider column.
        let provider = if !meta.copyright.is_empty() {
            meta.copyright
        } else {
            meta.company
        };
        plugins.push(Plugin {
            file,
            name,
            title,
            version: meta.version,
            provider,
        });
    }
}

impl Devices {
    pub(in super::super) fn count(&self) -> usize {
        self.plugins.len()
    }
    pub(in super::super) fn discover() -> Self {
        let mut result = Self::default();
        for dir in search_dirs() {
            if dir.is_dir() {
                scan_dir(&dir, &mut result.plugins);
            }
        }
        result.plugins.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        });
        result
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
        let worker = openbve_plugin_host::worker_for(&std::env::current_exe()?)
            .context("Missing input configuration worker")?;
        let install = worker
            .parent()
            .context("Missing worker directory")?
            .to_owned();
        let plugin_file = p.file.clone();
        let plugin_name = p.name.clone();
        let plugin_parent = p
            .file
            .parent()
            .and_then(|d| d.parent())
            .and_then(|d| d.parent())
            .map(Path::to_owned);
        let cfg = settings().join("InputDevicePlugins").join(&plugin_name);
        fs::create_dir_all(&cfg)?;
        // Run the modal plugin configuration dialog off the UI thread so the launcher never freezes.
        std::thread::spawn(move || {
            let _ = run_config_worker(
                &worker,
                &install,
                plugin_parent.as_deref(),
                &plugin_file,
                &plugin_name,
                &cfg,
            );
        });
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

fn run_config_worker(
    worker: &Path,
    install: &Path,
    openbve_root: Option<&Path>,
    plugin_file: &Path,
    plugin_name: &str,
    cfg: &Path,
) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for dll in [
        "OpenBveApi.dll",
        "OpenTK.dll",
        "LibRender2.dll",
        "TrainManager.dll",
        "RouteManager2.dll",
    ] {
        let src = [Some(install), openbve_root]
            .into_iter()
            .flatten()
            .map(|dir| dir.join(dll))
            .find(|p| p.is_file());
        if let Some(src) = src {
            fs::copy(src, root.join(dll))?;
        }
    }
    let exe = root.join("openbve-plugin-worker.exe");
    fs::copy(worker, &exe)?;
    let isolated = root.join("InputDevicePlugins");
    fs::create_dir(&isolated)?;
    let copy = isolated.join(plugin_name);
    fs::copy(plugin_file, &copy)?;
    let sidecar_cfg = plugin_file.with_extension("dll.config");
    if sidecar_cfg.is_file() {
        let _ = fs::copy(sidecar_cfg, isolated.join(format!("{plugin_name}.config")));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_reads_input_device_dlls_with_pe_metadata() {
        let devices = Devices::discover();
        #[cfg(windows)]
        {
            let installed =
                PathBuf::from(r"C:\Program Files (x86)\openBVE\Data\InputDevicePlugins");
            if installed.is_dir() {
                assert!(devices.count() >= 5);
                let ddg = devices
                    .plugins
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case("DenshaDeGoInput.dll"));
                assert!(ddg.is_some());
                if let Some(p) = ddg {
                    assert!(p.title.contains("Densha de GO"));
                    assert!(!p.version.is_empty());
                    assert!(p.provider.contains("openBVE") || p.provider.contains("OpenBVE"));
                }
            }
        }
        let _ = devices.count();
    }
}
