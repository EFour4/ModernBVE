//! Process log and input queues shared by desktop and headless runs.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, mpsc},
    time::Duration,
};
use time::OffsetDateTime;
mod bridge;
mod console;
pub use bridge::{Request, receive};
pub use console::Console;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}
impl std::str::FromStr for Level {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "trace" => Self::Trace,
            "debug" => Self::Debug,
            "info" => Self::Info,
            "warn" => Self::Warn,
            "error" => Self::Error,
            _ => bail!("expected trace, debug, info, warn or error"),
        })
    }
}
const CHANNELS: [&str; 8] = [
    "all", "render", "rhi", "texture", "light", "sim", "ats", "audio",
];
struct Log {
    files: Vec<File>,
    console: bool,
    level: Level,
    tail: VecDeque<Value>,
}
static LOG: OnceLock<Mutex<Log>> = OnceLock::new();
pub fn directory() -> Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("logs"))
}
pub fn timestamp() -> String {
    let t = OffsetDateTime::now_utc();
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}
pub fn log(level: Level, channel: &str, message: impl AsRef<str>) {
    event(level, channel, message, Value::Null);
}
pub fn event(level: Level, channel: &str, message: impl AsRef<str>, fields: Value) {
    let Some(mut sink) = LOG.get().and_then(|l| l.lock().ok()) else {
        return;
    };
    if level < sink.level && level < Level::Info {
        return;
    }
    let t = OffsetDateTime::now_utc();
    let timestamp = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    );
    let mut line = json!({
        "utc":timestamp,
        "level":format!("{level:?}").to_ascii_lowercase(),
        "channel":channel,
        "message":message.as_ref()
    });
    if !fields.is_null() {
        line["fields"] = fields;
    }
    if level >= sink.level {
        let text = format!("{line}\n");
        sink.files
            .retain_mut(|f| match f.write_all(text.as_bytes()) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("Log write failed: {e}");
                    false
                }
            });
        if sink.console {
            let _ = std::io::stderr().write_all(text.as_bytes());
        }
    }
    if sink.tail.len() >= 2048 {
        sink.tail.pop_front();
    }
    sink.tail.push_back(line);
}
fn terminal_reply(text: String) {
    if LOG
        .get()
        .and_then(|l| l.lock().ok())
        .is_some_and(|s| s.console && s.level > Level::Info)
    {
        let _ = writeln!(std::io::stdout(), "{text}");
    }
    info("sim", text);
}
pub fn info(channel: &str, message: impl AsRef<str>) {
    log(Level::Info, channel, message);
}
pub fn tail(filter: &str, skip: usize, count: usize) -> Result<Vec<Value>> {
    ensure!(CHANNELS.contains(&filter), "unknown channel");
    let sink = LOG
        .get()
        .context("log unavailable")?
        .lock()
        .map_err(|_| anyhow::anyhow!("log lock"))?;
    let mut lines = sink
        .tail
        .iter()
        .rev()
        .filter(|v| filter == "all" || v["channel"] == filter)
        .skip(skip)
        .take(count.min(2048))
        .cloned()
        .collect::<Vec<_>>();
    lines.reverse();
    Ok(lines)
}
/// Read the process log backwards in bounded chunks. Per-texture debug
/// records may have already displaced startup messages from the UI ring.
pub fn file_tail(filter: &str, count: usize) -> Result<Vec<Value>> {
    ensure!(CHANNELS.contains(&filter), "unknown channel");
    ensure!((1..=2048).contains(&count), "count must be 1..2048");
    read_tail(File::open(directory()?.join("latest.log"))?, filter, count)
}
fn read_tail(mut file: File, filter: &str, count: usize) -> Result<Vec<Value>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut offset = file.metadata()?.len();
    let mut lines = Vec::new();
    let mut carry = Vec::new();
    while offset > 0 && lines.len() < count {
        let size = offset.min(65536) as usize;
        offset -= size as u64;
        file.seek(SeekFrom::Start(offset))?;
        let mut data = vec![0; size];
        file.read_exact(&mut data)?;
        data.append(&mut carry);
        let mut chunks = data.rsplit(|&v| v == b'\n').peekable();
        while let Some(raw) = chunks.next() {
            if offset > 0 && chunks.peek().is_none() {
                ensure!(raw.len() < 1 << 20, "oversize log record");
                carry.extend_from_slice(raw);
            } else if let Ok(v) = serde_json::from_slice::<Value>(raw)
                && (filter == "all" || v["channel"] == filter)
            {
                lines.push(v);
                if lines.len() == count {
                    break;
                }
            }
        }
    }
    lines.reverse();
    Ok(lines)
}

fn enabled(c: &crate::Config) -> bool {
    ["debugLog", "Debug logging"].iter().any(|k| {
        c.get("verbosity", k)
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
    })
}
pub fn start(opts: &crate::Options, config: &crate::Config) -> Result<bridge::Runtime> {
    let console = config.get("verbosity", "console") == Some("true")
        || opts.console
        || std::env::var("OPENBVE_CONSOLE").as_deref() == Ok("1");
    #[cfg(windows)]
    if !console && opts.frames.is_none() && !opts.probe {
        openbve_rhi::desktop::detach_private_console();
    }
    let level = opts.log_level.unwrap_or(if enabled(config) {
        Level::Debug
    } else {
        Level::Info
    });
    let dir = directory()?;
    let mut files = Vec::new();
    let open = |p: &Path, append| -> Result<File> {
        crate::safety::check_capture(p, opts.train.as_deref(), opts.route.as_deref())?;
        Ok(File::options()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(p)?)
    };
    let latest = dir.join("latest.log");
    let dated = dir.join(format!("modernbve-{}.log", timestamp()));
    if let Err(e) = fs::create_dir_all(&dir)
        .map_err(anyhow::Error::from)
        .and_then(|()| {
            files.push(open(&dated, true)?);
            files.push(open(&latest, false)?);
            Ok(())
        })
    {
        eprintln!("Unable to write default logs: {e}");
    }
    if let Some(p) = &opts.log_file {
        ensure!(
            !p.exists()
                || p.extension().is_some_and(
                    |e| e.eq_ignore_ascii_case("log") || e.eq_ignore_ascii_case("jsonl")
                ),
            "refusing to append to a non-log file"
        );
        if ![&dated, &latest].iter().any(|f| {
            f.canonicalize()
                .is_ok_and(|a| p.canonicalize().ok() == Some(a))
        }) {
            files.push(open(p, true).with_context(|| format!("opening log {}", p.display()))?);
        }
    }
    LOG.set(Mutex::new(Log {
        files,
        console,
        level,
        tail: VecDeque::new(),
    }))
    .map_err(|_| anyhow::anyhow!("duplicate logger"))?;
    info(
        "sim",
        format!(
            "{} pid={} console={console} level={level:?}",
            crate::MODERNBVE_VERSION_DISPLAY,
            std::process::id()
        ),
    );
    let temporal = std::env::current_exe()?.with_file_name("temporal");
    let dlls = fs::read_dir(temporal)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
        })
        .map(|x| x.file_name())
        .collect::<Vec<_>>();
    info(
        "rhi",
        format!(
            "NGX/DLSS/FSR sidecars={dlls:?}. Profiles native/ultra quality/quality/balanced/performance/ultra performance, DLSS auto/J/K, RR auto/D/E/F, FSR FG 2x, DLSS FG 2x-4x subject to SDK capability query."
        ),
    );
    bridge::start(
        console,
        opts.bridge || enabled(config) || config.get("verbosity", "mcpBridge") == Some("true"),
        dir,
    )
}
pub fn options(c: &crate::Config) {
    let mut section = "";
    let mut fields = std::collections::BTreeMap::<String, Vec<&str>>::new();
    for raw in c.as_str().lines() {
        let line = raw
            .trim_start_matches('\u{feff}')
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.trim();
        } else if let Some((k, v)) = line.split_once('=') {
            let key = k.trim();
            let property = format!("{section}.{key}").to_lowercase().replace(' ', "");
            let seen = fields.entry(property).or_default();
            if seen.is_empty() {
                let value = c.get(section, key).unwrap_or(v.trim());
                event(
                    Level::Info,
                    "sim",
                    format!("options.cfg [{section}] {key} = {value}"),
                    json!({"section":section,"key":key,"value":value}),
                );
            }
            seen.push(v.trim());
        } else if !line.is_empty() {
            info("sim", format!("options.cfg [{section}] {line}"));
        }
    }
    for (k, values) in fields {
        if values.len() > 1 {
            log(Level::Warn, "sim", format!("duplicate {k} = {values:?}"));
        }
    }
    let resolved = crate::device_settings(c).anisotropy;
    let level = c.get("quality", "anisotropicFilteringLevel");
    let maximum = c.get("quality", "anisotropicFilteringMaximum");
    let conflict = level
        .and_then(|x| x.parse::<u32>().ok())
        .is_some_and(|x| x != 0 && x != u32::from(resolved));
    log(
        if conflict { Level::Warn } else { Level::Info },
        "texture",
        format!(
            "anisotropy level={level:?} maximum={maximum:?} resolved={resolved}x conflict={conflict}"
        ),
    );
}
#[test]
fn verbosity_matches_options_cs() {
    assert!(enabled(&crate::Config::parse(
        "[verbosity]\ndebugLog = true"
    )));
    assert!(enabled(&crate::Config::parse(
        "[verbosity]\nDebug logging = true"
    )));
    assert!(!enabled(&crate::Config::default()));
}

#[test]
fn file_filter_crosses_chunk_boundary_and_skips_partial_records() -> Result<()> {
    let mut file = tempfile::tempfile()?;
    writeln!(file, "{}", json!({"channel":"rhi","message":"屯門"}))?;
    writeln!(
        file,
        "{}",
        json!({"channel":"texture","message":"x".repeat(66000)})
    )?;
    writeln!(file, "{}", json!({"channel":"rhi","message":"second"}))?;
    write!(file, "{{")?;
    let tail = read_tail(file, "rhi", 2)?;
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0]["message"], "屯門");
    assert_eq!(tail[1]["message"], "second");
    Ok(())
}
