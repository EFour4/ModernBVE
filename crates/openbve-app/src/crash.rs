//! Fatal reports must not depend on the render device, logger mutex or the UI event loop.
use crate::debug;
use std::{
    env, fs,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
static DESKTOP: AtomicBool = AtomicBool::new(false);
static REPORTING: AtomicBool = AtomicBool::new(false);
static CONTEXT: Mutex<String> = Mutex::new(String::new());
static POSITION: AtomicU64 = AtomicU64::new(f64::NAN.to_bits());
const REGISTRY: &[(&str, &[&str])] = &[
    ("MBVE-RHI-1001", &["887a0006", "device_hung"]),
    ("MBVE-RHI-1002", &["887a0005", "device_removed", "887a0007"]),
    ("MBVE-RHI-1003", &["device_lost", "device lost"]),
    (
        "MBVE-RHI-1004",
        &[
            "out of memory",
            "out_of_device_memory",
            "8007000e",
            "texture budget",
        ],
    ),
    ("MBVE-RHI-1005", &["shader", "pipeline", "pso"]),
    ("MBVE-RHI-1006", &["swapchain", "presenting"]),
    (
        "MBVE-RHI-1007",
        &["ray tracing", "acceleration structure", "blas", "tlas"],
    ),
    (
        "MBVE-RHI-1008",
        &["direct3d", "dxgi", "vulkan", "lighting graph", "gpu", "rhi"],
    ),
    ("MBVE-ATS-4001", &["1114", "plugin", "ats worker"]),
    ("MBVE-AUD-5001", &["wasapi", "audio"]),
    (
        "MBVE-FMT-2001",
        &["parse", "route", "train.dat", "encoding", "asset"],
    ),
    ("MBVE-SIM-3001", &["simulation", "train", "physics"]),
];
fn classify(reason: &str) -> &'static str {
    let s = reason.to_ascii_lowercase();
    REGISTRY
        .iter()
        .find_map(|(code, keys)| keys.iter().any(|k| s.contains(k)).then_some(*code))
        .unwrap_or("MBVE-SYS-9002")
}
pub fn context(s: &str) {
    if let Ok(mut c) = CONTEXT.lock() {
        s.clone_into(&mut c);
    }
}
pub fn update_settings(c: &crate::Config) {
    if let Ok(mut context) = CONTEXT.lock()
        && let Some((header, _)) = context.split_once("\nSettings\n")
    {
        *context = format!("{header}\nSettings\n{}", c.as_str());
    }
}
pub fn position(m: f64) {
    POSITION.store(m.to_bits(), Ordering::Relaxed);
}
fn scrub(mut text: String) -> String {
    for var in ["USERPROFILE", "HOME", "USERNAME", "USER"] {
        if let Ok(v) = env::var(var)
            && !v.is_empty()
            && v != "/"
        {
            for pat in [v.replace('\\', "\\\\"), v.replace('\\', "/"), v] {
                let mut from = 0;
                while let Some(i) = text[from..].char_indices().find_map(|(i, _)| {
                    text[from + i..]
                        .get(..pat.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(&pat))
                        .then_some(from + i)
                }) {
                    text.replace_range(i..i + pat.len(), "<USER>");
                    from = i + 6;
                }
            }
        }
    }
    text.lines()
        .filter(|line| {
            !["token", "password", "authorization"]
                .iter()
                .any(|k| line.to_ascii_lowercase().contains(k))
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn report(code: &str, reason: &str) {
    if REPORTING.swap(true, Ordering::AcqRel) {
        return;
    }
    let dir = debug::directory().unwrap_or_else(|_| env::temp_dir().join("ModernBVE-logs"));
    let _ = fs::create_dir_all(&dir);
    let tail = debug::file_tail("all", 100)
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let context = CONTEXT.try_lock().map(|c| c.clone()).unwrap_or_default();
    let os = env::consts::OS;
    let cpu = env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| env::consts::ARCH.to_owned());
    let pass = openbve_rhi::profile::breadcrumb();
    let trace = std::backtrace::Backtrace::force_capture();
    let text = scrub(format!(
        "{code} {reason}\n{} commit {}\nOS {os}, CPU {cpu}\nlast pass {pass}, position {:.3} m\n{context}\nReporting thread backtrace\n{trace}\nLast 100 log records\n{tail}\n",
        crate::MODERNBVE_VERSION_DISPLAY,
        option_env!("MODERNBVE_COMMIT").unwrap_or("source archive"),
        f64::from_bits(POSITION.load(Ordering::Relaxed))
    ));
    let path = dir.join(format!("crash-{}.log", debug::timestamp()));
    let result = fs::write(&path, text);
    eprintln!("{code} crash report {} {result:?}", path.display());
    #[cfg(windows)]
    if DESKTOP.load(Ordering::Relaxed) {
        use openbve_rhi::faults::dialog;
        if dialog(&format!(
            "ModernBVE stopped ({code}).\n{}\nOpen the logs folder?",
            if result.is_ok() {
                "Review the crash report before sharing."
            } else {
                "Could not write the crash report."
            }
        )) {
            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
        }
        if dialog("Open the ModernBVE GitHub issue form? No files are uploaded automatically.") {
            let _ = std::process::Command::new("explorer.exe")
                .arg("https://github.com/EFour4/ModernBVE/issues/new/choose")
                .spawn();
        }
    }
}
pub fn desktop() {
    DESKTOP.store(true, Ordering::Relaxed);
}
pub fn install(desktop: bool) {
    DESKTOP.store(desktop, Ordering::Relaxed);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report("MBVE-SYS-9001", &info.to_string());
        previous(info);
    }));
    #[cfg(windows)]
    if let Err(e) = openbve_rhi::faults::install(|code| {
        report("MBVE-SYS-9999", &format!("Win32 SEH 0x{code:08X}"))
    }) {
        eprintln!("SEH reporter unavailable {e}");
    }
}
pub fn fatal(error: &anyhow::Error) {
    let mut reason = format!("{error:#}");
    if let Some(raw) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>()?.raw_os_error())
    {
        reason.push_str(&format!(" OS {raw} (0x{raw:08X})"));
    }
    report(classify(&reason), &reason);
}
