//! CPU texture streaming, GPU residency and portable block sampling.
//!
//! LibRender2/Textures/TextureManager.cs:792–814 uploads top-left RGBA8
//! and generates mipmaps *after* the keying done by OpenBveApi/Textures.
//! Start with the same pixels from openbve-formats. Studio's bve-editor
//! renderer.rs:2240–2268 only uploads a single level. We stream individual
//! BC levels through storage buffers so the same byte layout works across
//! all three backends without requiring compressed texture views.

mod blocks;
pub(crate) mod mips;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};

use mips::{levels, validate};
use openbve_formats::RawImageRgba8;
use openbve_rhi::{BufferKind, Device, RhiError};
use thiserror::Error;

/// Requires a storage array named `data:array<u32>`. The offset in
/// `sample_mip(offset, uv)` is a word index into that array.
pub const SAMPLE_WGSL: &str = include_str!("sample.wgsl");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Compression {
    /// Red
    Bc4 = 4,
    /// Red and green
    Bc5 = 5,
    /// RGBA, mode 6
    Bc7 = 7,
}

#[derive(Debug, Error)]
pub enum TextureError {
    #[error("invalid or oversized RGBA8 image")]
    Image,
    #[error("texture transcoder failed to start")]
    Spawn(#[from] std::io::Error),
    #[error("texture transcoder has stopped")]
    Stopped,
    #[error("mip of {0} bytes exceeds residency budget")]
    Budget(usize),
    #[error(transparent)]
    Device(#[from] RhiError),
}

/// Identifies an immutable image and compression choice. Allocate a fresh ID
/// on reload to avoid mixing mips from different versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MipKey {
    pub texture: TextureId,
    /// Zero is full resolution.
    pub level: u32,
}

#[derive(Debug)]
pub struct Mip {
    key: MipKey,
    words: Vec<u32>,
}

impl Mip {
    pub fn key(&self) -> MipKey {
        self.key
    }
    /// Width, height, compression tag then tightly packed BC blocks in
    /// row-major order with edge replication. All words are little-endian.
    pub fn words(&self) -> &[u32] {
        &self.words
    }
}

fn encode(
    texture: TextureId,
    image: RawImageRgba8,
    format: Compression,
) -> Result<impl Iterator<Item = Mip>, TextureError> {
    Ok(levels(image, format)?
        .into_iter()
        .enumerate()
        .rev()
        .map(move |(level, image)| Mip {
            key: MipKey {
                texture,
                level: level as u32,
            },
            words: blocks::encode(&image, format),
        }))
}

/// Synchronous counterpart of [Transcoder] for offline baking.
pub fn transcode(
    texture: TextureId,
    image: RawImageRgba8,
    format: Compression,
) -> Result<Vec<Mip>, TextureError> {
    Ok(encode(texture, image, format)?.collect())
}

type Job = (TextureId, RawImageRgba8, Compression);

/// Bounded background stream. Each job produces 1 + floor(log2(max(w,h)))
/// mips, coarsest first. A full output queue pauses the worker.
pub struct Transcoder {
    jobs: Option<SyncSender<Job>>,
    output: Option<Receiver<Result<Mip, TextureError>>>,
    worker: Option<JoinHandle<()>>,
}

impl Transcoder {
    /// Capacity in source images and ready mip levels, minimum one.
    pub fn new(capacity: u16) -> Result<Self, TextureError> {
        let capacity = usize::from(capacity.max(1));
        let (jobs, pending) = mpsc::sync_channel::<Job>(capacity);
        let (ready, output) = mpsc::sync_channel(capacity);
        let worker = thread::Builder::new()
            .name("texture-bc".into())
            .spawn(move || {
                for (id, image, format) in pending {
                    match encode(id, image, format) {
                        Ok(chain) => {
                            for mip in chain {
                                if ready.send(Ok(mip)).is_err() {
                                    return;
                                }
                            }
                        }
                        Err(error) => {
                            if ready.send(Err(error)).is_err() {
                                return;
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            jobs: Some(jobs),
            output: Some(output),
            worker: Some(worker),
        })
    }

    /// Enqueue without blocking the render thread. If the queue is full,
    /// ownership of the source is returned so it can be retried later.
    #[must_use = "retry if the transcoder is busy"]
    pub fn try_submit(
        &self,
        id: TextureId,
        image: RawImageRgba8,
        format: Compression,
    ) -> Result<Option<RawImageRgba8>, TextureError> {
        validate(&image)?;
        match self
            .jobs
            .as_ref()
            .ok_or(TextureError::Stopped)?
            .try_send((id, image, format))
        {
            Ok(()) => Ok(None),
            Err(mpsc::TrySendError::Full((_, image, _))) => Ok(Some(image)),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(TextureError::Stopped),
        }
    }

    pub fn try_recv(&self) -> Result<Option<Mip>, TextureError> {
        match self
            .output
            .as_ref()
            .ok_or(TextureError::Stopped)?
            .try_recv()
        {
            Ok(result) => result.map(Some),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(TextureError::Stopped),
        }
    }

    /// Wait for a level, e.g. when priming the initial scene.
    pub fn recv(&self) -> Result<Mip, TextureError> {
        self.output
            .as_ref()
            .ok_or(TextureError::Stopped)?
            .recv()
            .map_err(|_| TextureError::Stopped)?
    }
}

impl Drop for Transcoder {
    fn drop(&mut self) {
        // Wake both a worker waiting for input and one blocked publishing a mip.
        self.output.take();
        self.jobs.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Resident<B> {
    last_used: u64,
    bytes: usize,
    buffer: B,
}

/// GPU LRU. Budget includes each mip's three-word sampling header.
pub struct MipCache<'a, D: Device> {
    device: &'a D,
    budget: usize,
    used: usize,
    entries: BTreeMap<MipKey, Resident<D::Buffer>>,
    lru: BTreeSet<(u64, MipKey)>,
    clock: u64,
}

impl<'a, D: Device> MipCache<'a, D> {
    pub fn new(device: &'a D, budget_bytes: usize) -> Self {
        Self {
            device,
            budget: budget_bytes,
            used: 0,
            entries: BTreeMap::new(),
            lru: BTreeSet::new(),
            clock: 0,
        }
    }

    pub fn resident_bytes(&self) -> usize {
        self.used
    }

    /// Exact level or nearest coarser fallback. Call [Self::get] to bind
    /// the result and refresh its recency.
    pub fn resolve(&self, key: MipKey) -> Option<MipKey> {
        let (&found, _) = self.entries.range(key..).next()?;
        (found.texture == key.texture).then_some(found)
    }

    pub fn get(&mut self, key: MipKey) -> Option<&D::Buffer> {
        let entry = self.entries.get_mut(&key)?;
        self.lru.remove(&(entry.last_used, key));
        self.clock = self.clock.saturating_add(1);
        entry.last_used = self.clock;
        self.lru.insert((self.clock, key));
        Some(&entry.buffer)
    }

    /// Bind a frame's resident levels, retaining the order used by draw
    /// packet mip indices. Resolve fallbacks before calling this method.
    pub fn get_many(&mut self, keys: &[MipKey]) -> Option<Vec<&D::Buffer>> {
        for &key in keys {
            self.get(key)?;
        }
        keys.iter()
            .map(|key| self.entries.get(key).map(|e| &e.buffer))
            .collect()
    }

    pub fn upload(&mut self, mip: &Mip) -> Result<(), TextureError> {
        let bytes = std::mem::size_of_val(mip.words());
        if bytes > self.budget {
            return Err(TextureError::Budget(bytes));
        }
        if self.get(mip.key).is_some() {
            return Ok(());
        }
        // Create first so a failed allocation leaves existing residency intact.
        let buffer = self
            .device
            .create_buffer(BufferKind::Storage, mip.words())?;
        while self.used > self.budget - bytes {
            let entry = self
                .lru
                .pop_first()
                .and_then(|(_, key)| self.entries.remove(&key))
                .ok_or(TextureError::Budget(bytes))?;
            self.used -= entry.bytes;
        }
        self.clock = self.clock.saturating_add(1);
        self.lru.insert((self.clock, mip.key));
        self.entries.insert(
            mip.key,
            Resident {
                last_used: self.clock,
                bytes,
                buffer,
            },
        );
        self.used += bytes;
        Ok(())
    }
}
