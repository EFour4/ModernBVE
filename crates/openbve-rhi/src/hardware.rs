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
/// User-requested ReBAR / DX12 `GPU_UPLOAD` policy (`--rebar auto|on|off`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RebarMode {
    #[default]
    Auto,
    On,
    Off,
}

impl RebarMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

impl std::str::FromStr for RebarMode {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            _ => Err("--rebar requires auto, on, or off"),
        }
    }
}

/// Active linear-buffer upload path chosen for a device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RebarUploadMode {
    #[default]
    StagingCopy,
    Dx12GpuUpload,
    VulkanRebar,
}

impl RebarUploadMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StagingCopy => "staging_copy",
            Self::Dx12GpuUpload => "dx12_gpu_upload",
            Self::VulkanRebar => "vulkan_rebar",
        }
    }
}

/// Live telemetry for the ReBAR / DX12 `GPU_UPLOAD` linear-buffer ring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebarStats {
    pub requested: RebarMode,
    pub mode: RebarUploadMode,
    pub ring_bytes: u64,
    pub uploaded_bytes: u64,
    pub uploads: u64,
    pub fallbacks: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HardwareCapabilities {
    pub vendor_id: u32,
    pub device_id: u32,
    pub architecture: &'static str,
    pub dedicated: u64,
    pub local_budget: u64,
    /// Zero is unknown, treated conservatively like a small BAR.
    pub host_visible_device_local_bytes: u64,
    /// True when DX12 reports `D3D12_FEATURE_DATA_D3D12_OPTIONS16::GPUUploadHeapSupported`.
    pub gpu_upload_heap: bool,
    /// Reserved linear-buffer ring size deducted from `pool()` when ReBAR / `GPU_UPLOAD` is active.
    pub rebar_ring_bytes: u64,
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
    pub const REBAR_MIN_HEAP_BYTES: u64 = GIB;
    pub const REBAR_MIN_DEDICATED_VRAM: u64 = 4 * GIB;
    pub const REBAR_RING_BYTES_SMALL: u64 = 32 << 20;
    pub const REBAR_RING_BYTES_LARGE: u64 = 64 << 20;

    /// Ring buffer size reserved for ReBAR / DX12 `GPU_UPLOAD` linear uploads.
    pub fn rebar_ring_size(self) -> u64 {
        if self.dedicated >= 12 * GIB {
            Self::REBAR_RING_BYTES_LARGE
        } else {
            Self::REBAR_RING_BYTES_SMALL
        }
    }

    /// Resolve whether DX12 `GPU_UPLOAD` or Vulkan ReBAR should be enabled for
    /// linear GPU buffers, returning `(upload_mode, reserved_ring_bytes)`.
    pub fn resolve_rebar(
        self,
        backend: crate::FeatureLevel,
        mode: RebarMode,
        over_budget: bool,
    ) -> (RebarUploadMode, u64) {
        if mode == RebarMode::Off || over_budget {
            return (RebarUploadMode::StagingCopy, 0);
        }
        let vram_ok = self.dedicated > Self::REBAR_MIN_DEDICATED_VRAM
            && self.local_budget > Self::REBAR_MIN_DEDICATED_VRAM;
        if !vram_ok {
            return (RebarUploadMode::StagingCopy, 0);
        }
        match backend {
            crate::FeatureLevel::Fl12_0
            | crate::FeatureLevel::Fl12_1
            | crate::FeatureLevel::Fl12_2 => {
                if self.gpu_upload_heap {
                    (RebarUploadMode::Dx12GpuUpload, self.rebar_ring_size())
                } else {
                    (RebarUploadMode::StagingCopy, 0)
                }
            }
            crate::FeatureLevel::Vulkan13 => {
                if self.host_visible_device_local_bytes > Self::REBAR_MIN_HEAP_BYTES {
                    (RebarUploadMode::VulkanRebar, self.rebar_ring_size())
                } else {
                    (RebarUploadMode::StagingCopy, 0)
                }
            }
            crate::FeatureLevel::Fl11_0 | crate::FeatureLevel::Fl11_1 => {
                (RebarUploadMode::StagingCopy, 0)
            }
        }
    }

    pub fn pool(self) -> u64 {
        // Leave headroom for desktop apps, driver heaps, ReBAR ring, and two-page overlap.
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
        gpu.min(ram)
            .min(spare)
            .saturating_sub(self.rebar_ring_bytes)
            .max(64 << 20)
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
        let device_id = [
            0x9a49u32, 0x67df, 0x731f, 0x73df, 0x744c, 0x7550, 0x1c03, 0x1f08, 0x2484, 0x2786,
            0x2c05,
        ][i];
        let rebar_heap = if matches!(i, 1 | 2 | 6 | 7) {
            256 << 20
        } else {
            dedicated
        };
        let gpu_upload_heap = matches!(i, 3..=5 | 8..=10);
        Some(Self {
            vendor_id,
            device_id,
            architecture: arch,
            dedicated,
            local_budget: dedicated,
            host_visible_device_local_bytes: rebar_heap,
            gpu_upload_heap,
            rebar_ring_bytes: 0,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FeatureLevel;

    #[test]
    fn rebar_policy_gates_small_bar_deducts_8g_pool_and_activates_16g() {
        let rx580 = HardwareCapabilities::simulated("rx580_4g").unwrap_or_default();
        assert_eq!(
            rx580.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, false),
            (RebarUploadMode::StagingCopy, 0)
        );
        assert_eq!(
            rx580.resolve_rebar(FeatureLevel::Vulkan13, RebarMode::On, false),
            (RebarUploadMode::StagingCopy, 0)
        );

        let mut rtx3070 = HardwareCapabilities::simulated("rtx3070_8g").unwrap_or_default();
        let base_pool = rtx3070.pool();
        let (dx12_mode, ring_8g) =
            rtx3070.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, false);
        assert_eq!(dx12_mode, RebarUploadMode::Dx12GpuUpload);
        assert_eq!(ring_8g, HardwareCapabilities::REBAR_RING_BYTES_SMALL);
        rtx3070.rebar_ring_bytes = ring_8g;
        assert_eq!(rtx3070.pool(), base_pool - ring_8g);
        // Over-budget or explicit off falls back cleanly.
        assert_eq!(
            rtx3070.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, true),
            (RebarUploadMode::StagingCopy, 0)
        );
        assert_eq!(
            rtx3070.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Off, false),
            (RebarUploadMode::StagingCopy, 0)
        );

        let rtx5070ti = HardwareCapabilities::simulated("rtx5070ti_16g").unwrap_or_default();
        assert_eq!(
            rtx5070ti.resolve_rebar(FeatureLevel::Fl12_2, RebarMode::Auto, false),
            (
                RebarUploadMode::Dx12GpuUpload,
                HardwareCapabilities::REBAR_RING_BYTES_LARGE
            )
        );
        assert_eq!(
            rtx5070ti.resolve_rebar(FeatureLevel::Vulkan13, RebarMode::Auto, false),
            (
                RebarUploadMode::VulkanRebar,
                HardwareCapabilities::REBAR_RING_BYTES_LARGE
            )
        );
        assert_eq!(
            rtx5070ti.resolve_rebar(FeatureLevel::Fl11_1, RebarMode::On, false),
            (RebarUploadMode::StagingCopy, 0)
        );
    }
}
