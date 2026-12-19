//! Device memory accounting. The OS budget says whether the adapter is
//! oversubscribed; the tally says how much of that the engine still owns.
use std::sync::atomic::{AtomicU64, Ordering};

/// Live placed resources, shared by a device and its loader queues.
#[derive(Debug, Default)]
pub struct Tally {
    device: AtomicU64,
    host: AtomicU64,
    count: AtomicU64,
}

impl Tally {
    pub fn add(&self, bytes: u64, host: bool) {
        self.counter(host).fetch_add(bytes, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn remove(&self, bytes: u64, host: bool) {
        let _ = self
            .counter(host)
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_sub(bytes))
            });
        let _ = self
            .count
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_sub(1))
            });
    }

    /// Device-local bytes, host-visible bytes and live allocations.
    pub fn snapshot(&self) -> (u64, u64, u64) {
        (
            self.device.load(Ordering::Relaxed),
            self.host.load(Ordering::Relaxed),
            self.count.load(Ordering::Relaxed),
        )
    }

    fn counter(&self, host: bool) -> &AtomicU64 {
        if host { &self.host } else { &self.device }
    }
}

/// One sample of adapter residency. OS fields are zero when unreported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryReport {
    /// Process usage of the local (dedicated VRAM) segment group.
    pub local_usage: u64,
    /// OS budget for the local segment group. Exceeding it demotes
    /// allocations to system memory and stalls every pass on PCIe.
    pub local_budget: u64,
    pub nonlocal_usage: u64,
    pub nonlocal_budget: u64,
    /// Engine-owned device-local placed resources.
    pub tracked_device: u64,
    /// Engine-owned upload and readback resources.
    pub tracked_host: u64,
    pub allocations: u64,
}

impl MemoryReport {
    pub fn from_tally(tally: &Tally) -> Self {
        let (tracked_device, tracked_host, allocations) = tally.snapshot();
        Self {
            tracked_device,
            tracked_host,
            allocations,
            ..Default::default()
        }
    }

    pub fn over_budget(&self) -> bool {
        self.local_budget != 0 && self.local_usage > self.local_budget
    }

    /// Local usage as a fraction of the budget, if the OS reports one.
    pub fn pressure(&self) -> Option<f64> {
        (self.local_budget != 0).then(|| self.local_usage as f64 / self.local_budget as f64)
    }

    pub fn summary(&self) -> String {
        format!(
            "vram {}/{} MiB{} shared {} MiB tracked device {} MiB host {} MiB in {} allocations",
            self.local_usage >> 20,
            self.local_budget >> 20,
            if self.over_budget() {
                " OVER BUDGET"
            } else {
                ""
            },
            self.nonlocal_usage >> 20,
            self.tracked_device >> 20,
            self.tracked_host >> 20,
            self.allocations
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tally_balances_and_reports_pressure() {
        let tally = Tally::default();
        tally.add(3 << 20, false);
        tally.add(1 << 20, true);
        tally.remove(1 << 20, false);
        let mut report = MemoryReport::from_tally(&tally);
        assert_eq!(report.tracked_device, 2 << 20);
        assert_eq!(report.tracked_host, 1 << 20);
        assert_eq!(report.allocations, 1);
        assert!(!report.over_budget());
        assert_eq!(report.pressure(), None);
        report.local_budget = 100;
        report.local_usage = 101;
        assert!(report.over_budget());
        assert!(report.summary().contains("OVER BUDGET"));
        // Never wrap when a removal races a reset.
        tally.remove(u64::MAX, true);
        tally.remove(0, true);
        assert_eq!(tally.snapshot(), (2 << 20, 0, 0));
    }
}
