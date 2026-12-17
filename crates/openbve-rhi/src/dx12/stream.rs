//! Budgeted copies. The loader has a separate direct queue on the same
//! physical device. It publishes SRVs only after the last transition retires.
use super::resources::{Allocation, Images};
use super::*;
use crate::{ArrayStream, ArrayUpload, TextureArray};
use gpu_allocator::MemoryLocation;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::Duration,
};

#[derive(Default)]
pub(super) struct Transfers {
    // Early drop drains the submission before its transfer and destination.
    pending: VecDeque<(Submission, Allocation, Rc<Allocation>)>,
    pool: Vec<(u64, Allocation)>,
}

impl Transfers {
    pub(super) fn poll(&mut self, owner: &Native) -> Result<bool> {
        // SAFETY: the queue's fence lives for the context's entire lifetime.
        let completed = unsafe { owner.fence.GetCompletedValue() };
        if completed == u64::MAX {
            return Err(RhiError::Driver("D3D12 device removed during upload"));
        }
        while self
            .pending
            .front()
            .is_some_and(|(s, _, _)| s.value <= completed)
        {
            if let Some((_, stage, _)) = self.pending.pop_front() {
                // SAFETY: every stage is a live linear buffer in bytes.
                let size = unsafe { stage.GetDesc().Width };
                if self.pool.len() < 3 && size <= 64 << 20 {
                    self.pool.push((size, stage));
                }
            }
        }
        if let Some(validation) = &owner.validation {
            validation.check()?;
        }
        Ok(self.pending.is_empty())
    }

    pub(super) fn staging(&mut self, owner: &Rc<Native>, size: u64) -> Result<Allocation> {
        self.poll(owner)?;
        if let Some(i) = self.pool.iter().position(|(n, _)| *n >= size) {
            return Ok(self.pool.swap_remove(i).1);
        }
        if self.pool.len() == 3 {
            self.pool.pop();
        }
        owner.bytes(
            size.next_multiple_of(1 << 20),
            MemoryLocation::CpuToGpu,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            false,
        )
    }

    pub(super) fn push(
        &mut self,
        submission: Submission,
        staging: Allocation,
        target: Rc<Allocation>,
    ) {
        self.pending.push_back((submission, staging, target));
    }

    pub(super) fn buffer(
        &mut self,
        owner: &Rc<Native>,
        target: &Dx12Buffer,
        words: &[u32],
        offset: u32,
    ) -> Result<()> {
        owner.check(&target.allocation.owner)?;
        let size = size_of_val(words);
        let staging = self.staging(owner, size as u64)?;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: staging has at least size bytes and was retired before reuse.
        unsafe {
            staging.Map(0, Some(&D3D12_RANGE::default()), Some(&mut ptr))?;
            if ptr.is_null() {
                return Err(RhiError::Driver("D3D12 upload map"));
            }
            std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), ptr.cast(), size);
            staging.Unmap(0, None);
        }
        let submission = owner.enqueue(|list| {
            // SAFETY: BufferUpload validated offset and length. Both allocations
            // remain live through the fence, with implicit COMMON decay.
            unsafe {
                list.CopyBufferRegion(
                    &**target.allocation,
                    offset.into(),
                    &*staging,
                    0,
                    size as u64,
                );
            }
            Ok(())
        })?;
        self.push(submission, staging, target.allocation.clone());
        Ok(())
    }
}

struct Array {
    resource: ID3D12Resource,
    levels: u32,
    layers: u32,
}

struct Complete {
    arrays: Vec<Array>,
    lease: mpsc::Sender<()>,
}

#[derive(Default)]
struct Progress {
    bytes: AtomicU64,
    cancelled: AtomicBool,
}

pub(super) struct Loader {
    owner: Rc<Native>,
    quota: SyncSender<u64>,
    result: Receiver<Result<Complete>>,
    progress: Arc<Progress>,
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.progress.cancelled.store(true, Ordering::Release);
        // Dropping quota wakes a blocked receiver. No join on the GUI thread.
    }
}

impl Loader {
    pub(super) fn start(owner: Rc<Native>, images: VecDeque<TextureArray>) -> Result<Self> {
        let (quota, budgets) = mpsc::sync_channel(1);
        let (tx, result) = mpsc::channel();
        let device = owner.device.clone();
        let info = owner.info.clone();
        let caps = owner.caps;
        let settings = owner.settings;
        let progress = Arc::new(Progress::default());
        progress.bytes.store(
            images.iter().map(|a| a.rgba.len() as u64).sum(),
            Ordering::Relaxed,
        );
        let state = progress.clone();
        thread::Builder::new()
            .name("dx12-page".into())
            .spawn(move || {
                let mut resident = Vec::new();
                let transfer = || -> Result<Vec<Array>> {
                    let device = Dx12Device::queue_context(device, caps, info, None, settings)?;
                    let mut arrays = Vec::new();
                    // A quota covers a redraw, not just one array. Small
                    // texture groups must not each cost an entire frame.
                    let mut budget = 0u64;
                    for image in images {
                        let levels = image.mip_levels;
                        let layers = image.layers;
                        let mut upload = ArrayUpload::new(image)?;
                        loop {
                            while budget == 0 {
                                budget = budgets
                                    .recv()
                                    .map_err(|_| RhiError::Driver("page cancelled"))?;
                            }
                            if state.cancelled.load(Ordering::Acquire) {
                                return Err(RhiError::Driver("page cancelled"));
                            }
                            // Keep at most three slices in flight even on a slow
                            // adapter or while headless preload grants quotas rapidly.
                            while device.1.borrow().pending.len() >= 3 {
                                device.uploads_ready()?;
                                if state.cancelled.load(Ordering::Acquire) {
                                    return Err(RhiError::Driver("page cancelled"));
                                }
                                thread::sleep(Duration::from_micros(200));
                            }
                            let before = upload.remaining_bytes();
                            let next = upload.advance(&device, budget)?;
                            let sent = before - upload.remaining_bytes();
                            state.bytes.fetch_sub(sent, Ordering::Relaxed);
                            // A partial transfer has less than one row of
                            // credit left. Wait for the next frame's quota.
                            budget = if next.is_some() {
                                budget.saturating_sub(sent)
                            } else {
                                0
                            };
                            if let Some(array) = next {
                                let image = array
                                    .0
                                    .image
                                    .as_ref()
                                    .ok_or(RhiError::Driver("missing page image"))?;
                                arrays.push(Array {
                                    resource: (**image).clone(),
                                    levels,
                                    layers,
                                });
                                resident.push(array);
                                break;
                            }
                        }
                    }
                    while !device.uploads_ready()? {
                        if state.cancelled.load(Ordering::Acquire) {
                            return Err(RhiError::Driver("page cancelled"));
                        }
                        thread::sleep(Duration::from_micros(200));
                    }
                    Ok(arrays)
                };
                let (lease, release) = mpsc::channel();
                if tx
                    .send(transfer().map(|arrays| Complete { arrays, lease }))
                    .is_ok()
                {
                    // The last SRV's drop disconnects this channel. Keeping all
                    // placed allocations here also moves heap destruction off-frame.
                    let _ = release.recv();
                }
                drop(resident);
                drop(state);
            })
            .map_err(|_| RhiError::Driver("starting DX12 page loader"))?;
        Ok(Self {
            owner,
            quota,
            result,
            progress,
        })
    }
}

impl ArrayStream<Dx12Array> for Loader {
    fn remaining_bytes(&self) -> u64 {
        self.progress.bytes.load(Ordering::Relaxed)
    }
    fn pump(&mut self, bytes: u64) -> Result<Option<Vec<Dx12Array>>> {
        let _ = self.quota.try_send(bytes);
        let done = match self.result.try_recv() {
            Ok(result) => result?,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => {
                return Err(RhiError::Driver("DX12 page loader stopped"));
            }
        };
        let mut result = Vec::new();
        for a in done.arrays {
            let slot = self.owner.array_slot(&a.resource, a.levels, a.layers)?;
            result.push(Dx12Array(Images {
                slot,
                image: None,
                _lease: Some(done.lease.clone()),
            }));
        }
        Ok(Some(result))
    }
}

#[test]
fn one_quota_covers_multiple_small_arrays() -> Result<()> {
    let device = Dx12Device::new(AdapterPreference::Warp)?;
    let images = (0..4)
        .map(|value| TextureArray {
            width: 16,
            height: 16,
            layers: 1,
            mip_levels: 1,
            rgba: vec![value; 1024],
        })
        .collect();
    let mut loader = Loader::start(device.0.clone(), images)?;
    let start = std::time::Instant::now();
    let mut quota = 4096;
    loop {
        if let Some(arrays) = loader.pump(quota)? {
            assert_eq!(arrays.len(), 4);
            assert_eq!(loader.remaining_bytes(), 0);
            break;
        }
        quota = 0;
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn rapid_page_switch_and_cancel_releases_loader_and_leases() -> Result<()> {
    let device = Dx12Device::new(AdapterPreference::Warp)?;
    let mut active = None;
    let mut workers = Vec::new();
    for step in 0..8 {
        let source = TextureArray {
            width: 512,
            height: 512,
            layers: 1,
            mip_levels: 1,
            rgba: vec![step; 1 << 20],
        };
        let mut loader = Loader::start(device.0.clone(), VecDeque::from([source]))?;
        workers.push(Arc::downgrade(&loader.progress));
        let start = std::time::Instant::now();
        loop {
            if let Some(next) = loader.pump(256 << 10)? {
                assert_eq!(next.len(), 1);
                active = Some(next);
                break;
            }
            if step % 2 == 1 {
                // Simulate a jump during a partial upload. No more budgets.
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(1));
        }
    }
    drop(active);
    let start = std::time::Instant::now();
    while workers.iter().any(|state| state.strong_count() != 0) {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
