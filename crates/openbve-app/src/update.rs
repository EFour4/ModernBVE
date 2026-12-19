//! One updater per desktop session. Network workers only return bytes.
//! Application files can change only after the last window and device close.
mod package;
mod release;
use crate::debug::{self, Level};
use anyhow::{Context, Result};
use openbve_formats::interface::Options;
use release::Release;
use std::thread::JoinHandle;

#[derive(Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading,
    Ready(Release, Vec<u8>),
    Failed,
}

#[derive(Default)]
pub struct Updater {
    pub state: State,
    pub dialog: bool,
    pub restart: bool,
    automatic: bool,
    job: Option<JoinHandle<Result<State>>>,
}

pub fn supported() -> bool {
    static PORTABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PORTABLE.get_or_init(|| package::portable(&crate::ui::install_dir()))
}

pub fn enabled(o: &Options) -> bool {
    o.get("interface", "autoUpdate")
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn verified(item: Release) -> Result<State> {
    let data = item.download()?;
    Ok(State::Ready(item, data))
}

impl Updater {
    pub fn startup(&mut self, o: &Options) {
        if matches!(self.state, State::Idle) && enabled(o) && supported() {
            self.check(true);
        }
    }

    fn schedule(&mut self, state: State, task: impl FnOnce() -> Result<State> + Send + 'static) {
        self.state = state;
        match std::thread::Builder::new()
            .name("release-check".into())
            .spawn(task)
        {
            Ok(job) => self.job = Some(job),
            Err(e) => self.failure(&e.to_string()),
        }
    }

    fn failure(&mut self, message: &str) {
        self.state = State::Failed;
        debug::log(Level::Warn, "update", message);
    }

    pub fn check(&mut self, automatic: bool) {
        if self.busy() {
            return;
        }
        self.automatic = automatic;
        self.schedule(State::Checking, move || {
            let Some(item) = release::check(&release::current_tag())? else {
                return Ok(State::Current);
            };
            if automatic {
                verified(item)
            } else {
                Ok(State::Available(item))
            }
        });
    }

    pub fn download(&mut self) {
        if let State::Available(_) = self.state
            && let State::Available(item) = std::mem::take(&mut self.state)
        {
            self.schedule(State::Downloading, move || verified(item));
        }
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn poll(&mut self, auto: bool) {
        if self.automatic && !auto {
            // An already running request can finish but may no longer install.
            self.automatic = false;
        }
        if self.job.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(job) = self.job.take()
        {
            match job.join() {
                Ok(Ok(result)) => self.state = result,
                Ok(Err(e)) => self.failure(&format!("{e:#}")),
                Err(_) => self.failure("Update worker stopped"),
            }
        }
    }

    pub fn on_exit(&self) -> bool {
        self.automatic && matches!(self.state, State::Ready(..))
    }

    pub fn finish(&mut self) {
        if !self.restart && !self.automatic {
            return;
        }
        let auto = crate::ui::options().is_ok_and(|o| enabled(&o));
        self.poll(auto);
        if (self.restart || self.on_exit())
            && let State::Ready(item, data) = &self.state
        {
            let root = crate::ui::install_dir();
            let apply = || -> Result<()> {
                package::install(&root, &item.folder, data)?;
                debug::log(Level::Info, "update", format!("Installed {}", item.tag));
                if self.restart {
                    std::process::Command::new(root.join("ModernBVE.exe"))
                        .current_dir(&root)
                        .spawn()
                        .context("Start ModernBVE manually")?;
                }
                Ok(())
            };
            if let Err(e) = apply() {
                debug::log(Level::Error, "update", format!("{e:#}"));
                #[cfg(windows)]
                if openbve_rhi::faults::dialog(&format!(
                    "ModernBVE update error\n{e:#}\n\nOpen GitHub releases?"
                )) {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg("https://github.com/EFour4/ModernBVE/releases")
                        .spawn();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_updates_require_explicit_consent() {
        let mut u = Updater::default();
        let o = Options::default();
        u.startup(&o);
        assert!(!u.busy());
        assert!(!enabled(&o));
        assert!(enabled(&Options::parse("[interface]\nautoUpdate = True")));
        u.automatic = true;
        u.poll(false);
        assert!(!u.automatic);
    }

    // Opt in to a live, read-only GitHub request and use an empty disposable
    // portable directory for every write. The normal suite runs offline.
    #[cfg(windows)]
    #[test]
    fn public_package_upgrade() -> Result<()> {
        if std::env::var_os("MBVE_VERIFY_RELEASE").is_none() {
            return Ok(());
        }
        let mut session = Updater {
            automatic: true,
            ..Default::default()
        };
        session.schedule(State::Checking, || {
            verified(release::check("v1.14.1.4rs-beta.4")?.context("Expected a newer release")?)
        });
        while session.busy() {
            session.poll(true);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(session.on_exit());
        let State::Ready(next, bytes) = session.state else {
            anyhow::bail!("No verified package")
        };
        let work = tempfile::tempdir()?;
        let root = work.path().join("模擬 train installation");
        package::test_layout(&root)?;
        let prefs = root.join("Settings/options.cfg");
        std::fs::create_dir(root.join("Settings"))?;
        std::fs::write(&prefs, b"retain")?;
        package::install(&root, &next.folder, &bytes)?;
        assert_eq!(std::fs::read(prefs)?, b"retain");
        assert_eq!(
            std::fs::read(root.join("ModernBVE.exe"))?.get(..2),
            Some(b"MZ".as_slice())
        );
        println!("Verified {} ({} bytes)", next.tag, bytes.len());
        Ok(())
    }
}
