//! One device snapshot shared by startup policy, streaming and the UI.
use std::sync::atomic::{AtomicUsize, Ordering};
const GIB: u64 = 1 << 30;
static WORKERS: AtomicUsize = AtomicUsize::new(0);
static LOADING_WORKERS: AtomicUsize = AtomicUsize::new(0);
pub fn workers() -> usize {
    match WORKERS.load(Ordering::Relaxed) {
        0 => (std::thread::available_parallelism().map_or(1, usize::from) / 3).clamp(1, 8),
        n => n,
    }
}
/// Foreground loading gates (initial load, station jumps, distant camera snaps)
/// have no concurrent 3D render loop and can safely use physical cores.
pub fn loading_workers() -> usize {
    match LOADING_WORKERS.load(Ordering::Relaxed) {
        0 => std::thread::available_parallelism()
            .map_or(1, usize::from)
            .clamp(1, 16),
        n => n,
    }
}
pub fn background() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::*;
        // SAFETY: the pseudo handle belongs to the calling asset thread only.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HardwareCapabilities {
    pub vendor_id: u32,
    pub architecture: &'static str,
    pub dedicated: u64,
    pub local_budget: u64,
    /// Zero is unknown, treated conservatively like a small BAR.
    pub host_visible_device_local_bytes: u64,
    pub total_ram: u64,
    pub available_ram: u64,
    pub logical: usize,
    pub physical: usize,
    pub hardware_rt: bool,
    pub bindless: bool,
    pub wave: [u32; 2],
    pub dlss: bool,
    pub rr: bool,
    pub fg: bool,
    pub mfg: bool,
    pub fsr: bool,
    pub fsr_fg: bool,
}
pub const PROFILES: [&str; 11] = [
    "intel_uhd_2g",
    "rx580_4g",
    "rx5700xt_8g",
    "rx6700xt_12g",
    "rx7900xtx_24g",
    "rx9070xt_16g",
    "gtx1060_6g",
    "rtx2060_6g",
    "rtx3070_8g",
    "rtx4070_12g",
    "rtx5070ti_16g",
];
pub(crate) fn can_trace(name: &str) -> bool {
    !name.to_ascii_uppercase().contains("GTX")
}
fn generation(id: u32, name: &str) -> &'static str {
    let upper = name.to_ascii_uppercase().replace(' ', "");
    let has = |s: &str| upper.contains(s);
    match id {
        0x10de if has("RTX50") || has("BLACKWELL") => "Blackwell",
        0x10de if has("RTX40") || has("ADA") => "Ada",
        0x10de if has("RTX30") => "Ampere",
        0x10de if has("RTX20") || has("GTX16") => "Turing",
        0x10de if has("GTX10") => "Pascal",
        0x1002 if has("RX9") => "RDNA4",
        0x1002 if has("RX7") => "RDNA3",
        0x1002 if has("RX6") => "RDNA2",
        0x1002
            if has("RX5")
                && upper.split_once("RX").is_some_and(|(_, s)| {
                    s.bytes().take_while(u8::is_ascii_digit).count() >= 4
                }) =>
        {
            "RDNA1"
        }
        0x1002 if has("RX5") || has("RX4") => "GCN",
        0x8086 if has("UHD") => "UHD",
        0x8086 if has("ARC") => "Xe",
        _ => "unknown",
    }
}
impl HardwareCapabilities {
    pub(crate) fn probe(vendor_id: u32, name: &str, dedicated: u64, budget: u64) -> Self {
        let logical = std::thread::available_parallelism().map_or(1, usize::from);
        let mut hw = Self {
            vendor_id,
            architecture: generation(vendor_id, name),
            dedicated,
            local_budget: match (dedicated, budget) {
                (0, 0) => GIB,
                (0, b) => b,
                (d, 0) => d,
                (d, b) => d.min(b),
            },
            logical,
            physical: logical,
            ..Default::default()
        };
        #[cfg(windows)]
        {
            use windows::Win32::System::SystemInformation::*;
            let mut status = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            let mut bytes = 0;
            // SAFETY: the memory structure includes its ABI size. The null query only returns a byte count.
            unsafe {
                if GlobalMemoryStatusEx(&mut status).is_ok() {
                    hw.total_ram = status.ullTotalPhys;
                    hw.available_ram = status.ullAvailPhys;
                }
                let _ = GetLogicalProcessorInformation(None, &mut bytes);
            }
            let size = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
            let mut entries = vec![
                SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default();
                (bytes as usize).div_ceil(size)
            ];
            // SAFETY: entries owns at least bytes bytes, is aligned, and stays alive during the query.
            if bytes > 0
                // SAFETY: entries has sufficient capacity for this byte count.
                && unsafe { GetLogicalProcessorInformation(Some(entries.as_mut_ptr()), &mut bytes) }
                    .is_ok()
            {
                hw.physical = entries
                    .iter()
                    .filter(|v| v.Relationship == RelationProcessorCore)
                    .count()
                    .clamp(1, logical);
            }
        }
        #[cfg(target_os = "linux")]
        if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
            let kb = |key: &str| {
                text.lines()
                    .find_map(|line| {
                        line.strip_prefix(key)?
                            .split_whitespace()
                            .next()?
                            .parse::<u64>()
                            .ok()
                    })
                    .unwrap_or_default()
                    * 1024
            };
            hw.total_ram = kb("MemTotal:");
            hw.available_ram = kb("MemAvailable:");
        }
        hw
    }
    pub fn workers(self) -> usize {
        (self.logical / 3).clamp(1, 8)
    }
    pub fn loading_workers(self) -> usize {
        self.physical.max(self.workers()).clamp(1, 16)
    }
    pub fn activate(self) {
        WORKERS.store(self.workers(), Ordering::Relaxed);
        LOADING_WORKERS.store(self.loading_workers(), Ordering::Relaxed);
    }
    pub fn constrained(self) -> bool {
        self.local_budget <= 4 * GIB
            || (1..=8 * GIB).contains(&self.total_ram)
            || (1..3 * GIB).contains(&self.available_ram)
    }
    pub fn pool(self) -> u64 {
        // Leave headroom for desktop apps, driver heaps and two-page overlap.
        let gpu = self.local_budget / 100 * 52;
        let ram = if self.total_ram == 0 {
            u64::MAX
        } else {
            self.total_ram / 4
        };
        let spare = if self.available_ram == 0 {
            u64::MAX
        } else {
            self.available_ram / 2
        };
        gpu.min(ram).min(spare).max(64 << 20)
    }
    pub fn texture_budget(self) -> u64 {
        self.pool() * 10 / 11
    }
    pub fn simulated(id: &str) -> Option<Self> {
        let i = PROFILES.iter().position(|&s| s == id)?;
        let vendor_id = match i {
            0 => 0x8086,
            1..=5 => 0x1002,
            _ => 0x10de,
        };
        let dedicated = [2, 4, 8, 12, 24, 16, 6, 6, 8, 12, 16][i] * GIB;
        let logical = [4, 6, 8, 12, 24, 16, 4, 8, 12, 16, 32][i];
        let total_ram = [8, 8, 16, 16, 64, 32, 16, 16, 16, 32, 64][i] * GIB;
        let dlss = i >= 7;
        let arch = generation(vendor_id, id);
        Some(Self {
            vendor_id,
            architecture: arch,
            dedicated,
            local_budget: dedicated,
            host_visible_device_local_bytes: if matches!(i, 1 | 2 | 6 | 7) {
                256 << 20
            } else {
                dedicated
            },
            logical,
            physical: logical.min(4).max(logical / 2),
            total_ram,
            available_ram: total_ram * 3 / 4,
            hardware_rt: matches!(i,3..=5|7..),
            bindless: i >= 2,
            wave: match i {
                0 => [8, 32],
                1 => [64, 64],
                2..=5 => [32, 64],
                _ => [32, 32],
            },
            dlss,
            rr: dlss,
            fg: i >= 9,
            mfg: i == 10,
            fsr: true,
            fsr_fg: true,
        })
    }
}
