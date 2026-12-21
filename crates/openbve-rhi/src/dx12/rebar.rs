//! DX12 `D3D12_HEAP_TYPE_GPU_UPLOAD` write-combine ring buffer for linear GPU buffers.
//!
//! Strictly enforces write-combine discipline: CPU writes occur exclusively via
//! sequential `copy_nonoverlapping` into persistently mapped slices, CPU reads are
//! forbidden, and 2D texture array uploads stay on linear staging + `CopyTextureRegion`.
use crate::{
    Result, RhiError,
    hardware::{RebarMode, RebarStats, RebarUploadMode},
    memory::Tally,
};
use std::{collections::VecDeque, sync::Arc};
use windows::Win32::Graphics::Direct3D12::*;

pub(super) struct RingSlice {
    pub offset: u64,
    pub size: u64,
    pub gpu_va: u64,
    end_offset: u64,
}

pub(super) struct RebarRing {
    resource: ID3D12Resource,
    mapped: *mut u8,
    gpu_base: u64,
    capacity: u64,
    head: u64,
    tail: u64,
    in_flight: VecDeque<(u64, u64)>,
    bytes_uploaded: u64,
    uploads: u64,
    fallbacks: u64,
    tally: Arc<Tally>,
}

impl RebarRing {
    /// Attempt to create a committed `D3D12_HEAP_TYPE_GPU_UPLOAD` ring buffer.
    /// Returns `Ok(None)` if the policy disables ReBAR or if the runtime rejects GPU_UPLOAD.
    pub(super) fn try_new(
        device: &ID3D12Device,
        capacity: u64,
        tally: Arc<Tally>,
    ) -> Result<Option<Self>> {
        if capacity == 0 {
            return Ok(None);
        }
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: capacity,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: committed GPU_UPLOAD linear buffer starts in GENERIC_READ; failure returns Err
        // cleanly so callers fall back to standard UPLOAD staging.
        let created = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut resource,
            )
        };
        if created.is_err() {
            return Ok(None);
        }
        let Some(resource) = resource else {
            return Ok(None);
        };
        let mut ptr = std::ptr::null_mut();
        // SAFETY: D3D12_RANGE { Begin: 0, End: 0 } tells the runtime the CPU will never
        // read from this write-combine GPU_UPLOAD buffer. The mapping remains valid until Drop.
        let mapped = unsafe {
            let empty_read = D3D12_RANGE { Begin: 0, End: 0 };
            if resource.Map(0, Some(&empty_read), Some(&mut ptr)).is_err() || ptr.is_null() {
                return Ok(None);
            }
            ptr.cast::<u8>()
        };
        // SAFETY: `resource` is a live committed buffer on `device`.
        let gpu_base = unsafe { resource.GetGPUVirtualAddress() };
        // GPU_UPLOAD consumes local dedicated VRAM, not host RAM.
        tally.add(capacity, false);
        Ok(Some(Self {
            resource,
            mapped,
            gpu_base,
            capacity,
            head: 0,
            tail: 0,
            in_flight: VecDeque::new(),
            bytes_uploaded: 0,
            uploads: 0,
            fallbacks: 0,
            tally,
        }))
    }

    pub(super) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    pub(super) fn reclaim(&mut self, completed_fence: u64) {
        while let Some(&(fence, end)) = self.in_flight.front() {
            if fence > completed_fence {
                break;
            }
            self.in_flight.pop_front();
            self.tail = end;
        }
        if self.in_flight.is_empty() {
            self.head = 0;
            self.tail = 0;
        }
    }

    /// Write `bytes` sequentially into the write-combine ring buffer using `copy_nonoverlapping`.
    /// Returns `None` if the upload is larger than half the ring or lacks free space.
    pub(super) fn write_bytes(
        &mut self,
        completed_fence: u64,
        bytes: &[u8],
        align: u64,
    ) -> Option<RingSlice> {
        self.reclaim(completed_fence);
        let size = bytes.len() as u64;
        if size == 0 || size > self.capacity / 2 {
            self.fallbacks += 1;
            return None;
        }
        let align = align.max(16);
        let offset = self.reserve_span(size, align)?;
        let end_offset = offset + size;
        // SAFETY: `offset + size <= self.capacity`, `self.mapped` is persistently mapped
        // write-combine memory, and `[offset..end_offset]` is disjoint from all in-flight spans.
        // Exclusive write via `copy_nonoverlapping` avoids any CPU read from WC memory.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.mapped.add(offset as usize),
                bytes.len(),
            );
        }
        self.head = end_offset;
        self.bytes_uploaded = self.bytes_uploaded.saturating_add(size);
        self.uploads = self.uploads.saturating_add(1);
        Some(RingSlice {
            offset,
            size,
            gpu_va: self.gpu_base + offset,
            end_offset,
        })
    }

    pub(super) fn write_words(
        &mut self,
        completed_fence: u64,
        words: &[u32],
        align: u64,
    ) -> Option<RingSlice> {
        let len = size_of_val(words);
        // SAFETY: `&[u32]` is contiguous little-endian POD memory valid for `len` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), len) };
        self.write_bytes(completed_fence, bytes, align)
    }

    pub(super) fn commit(&mut self, fence_value: u64, slice: &RingSlice) {
        self.in_flight.push_back((fence_value, slice.end_offset));
    }

    pub(super) fn record_fallback(&mut self) {
        self.fallbacks = self.fallbacks.saturating_add(1);
    }

    pub(super) fn stats(&self, requested: RebarMode) -> RebarStats {
        RebarStats {
            requested,
            mode: RebarUploadMode::Dx12GpuUpload,
            ring_bytes: self.capacity,
            uploaded_bytes: self.bytes_uploaded,
            uploads: self.uploads,
            fallbacks: self.fallbacks,
        }
    }

    fn reserve_span(&self, size: u64, align: u64) -> Option<u64> {
        let aligned = self.head.checked_next_multiple_of(align)?;
        if self.in_flight.is_empty() {
            return (size <= self.capacity).then_some(0);
        }
        if self.head >= self.tail {
            if aligned
                .checked_add(size)
                .is_some_and(|e| e <= self.capacity)
            {
                return Some(aligned);
            }
            // Wrap around to offset 0 only if strictly behind `tail`.
            if size < self.tail {
                return Some(0);
            }
            None
        } else {
            // Wrapped: free region is `[aligned .. self.tail)`.
            aligned
                .checked_add(size)
                .is_some_and(|e| e < self.tail)
                .then_some(aligned)
        }
    }

    pub(super) fn check_device_ok(completed_fence: u64) -> Result<()> {
        if completed_fence == u64::MAX {
            return Err(RhiError::Driver("D3D12 device removed during GPU_UPLOAD"));
        }
        Ok(())
    }
}

impl Drop for RebarRing {
    fn drop(&mut self) {
        // SAFETY: all submissions using this ring are retired before `Native` drops.
        unsafe {
            self.resource.Unmap(0, None);
        }
        self.tally.remove(self.capacity, false);
    }
}
