//! Frame-local CPU intervals and delayed GPU results. No query waits in the logger.
use std::{cell::RefCell, time::Instant};

#[derive(Clone, Copy, Debug, Default)]
#[repr(usize)]
pub enum Pass {
    #[default]
    Sim,
    Upload,
    Build,
    Visibility,
    Raster,
    Lighting,
    Resolve,
    Ui,
    Tlas,
    Wait,
}
/// Simulation and fence waits run only on the CPU.
pub const GPU_PASSES: std::ops::Range<usize> = Pass::Upload as usize..Pass::Wait as usize;
pub const LABELS: [&str; Pass::Wait as usize + 1] = [
    "Sim/Plugin",
    "PageUpload/Staging",
    "BLASBuild/Compact",
    "Visibility/HiZ",
    "PrimaryRaster",
    "Lighting/RT",
    "Denoiser/TAA",
    "Cab/UI",
    "TLAS",
    "CPUFenceWait",
];
pub type Times = [f64; LABELS.len()];
#[derive(Default, Clone, Copy)]
pub struct Sample {
    pub frame: u64,
    /// Texture worker totals retired since the previous nonblocking poll.
    /// They overlap the main queue and must not be added to frame latency.
    pub stream_cpu_ms: f64,
    pub stream_gpu_ms: f64,
    pub cpu: Times,
    pub gpu: Option<(u64, Times)>,
}
#[derive(Default)]
struct State {
    last: Option<Instant>,
    pass: Pass,
    sample: Sample,
}
thread_local! {static STATE:RefCell<State>=RefCell::default();}
pub fn begin(frame: u64, gpu: Option<(u64, Times)>) {
    STATE.with_borrow_mut(|s| {
        *s = State {
            last: Some(Instant::now()),
            sample: Sample {
                frame,
                gpu,
                ..Default::default()
            },
            ..Default::default()
        }
    });
}
#[cfg(windows)]
pub(crate) fn stream(cpu_ns: u64, gpu_ns: u64) {
    STATE.with_borrow_mut(|s| {
        s.sample.stream_cpu_ms += cpu_ns as f64 * 1e-6;
        s.sample.stream_gpu_ms += gpu_ns as f64 * 1e-6;
    });
}
pub fn last_gpu_ms(pass: Pass) -> Option<f64> {
    STATE.with_borrow(|s| s.sample.gpu.map(|(_, times)| times[pass as usize]))
}
pub fn current() -> Pass {
    STATE.with_borrow(|s| s.pass)
}
static LAST: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub fn breadcrumb() -> &'static str {
    LABELS[LAST.load(std::sync::atomic::Ordering::Relaxed)]
}
pub fn switch(pass: Pass) -> Pass {
    LAST.store(pass as usize, std::sync::atomic::Ordering::Relaxed);
    STATE.with_borrow_mut(|s| {
        if let Some(last) = s.last {
            let now = Instant::now();
            s.sample.cpu[s.pass as usize] += (now - last).as_secs_f64() * 1000.;
            s.last = Some(now);
        }
        std::mem::replace(&mut s.pass, pass)
    })
}
pub fn finish() -> Sample {
    switch(Pass::Sim);
    STATE.with_borrow_mut(|s| {
        s.last = None;
        s.sample
    })
}
