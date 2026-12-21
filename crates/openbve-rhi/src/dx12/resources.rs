use super::*;
use gpu_allocator::MemoryLocation;

pub(super) struct Allocation {
    pub owner: Rc<Native>,
    resource: ManuallyDrop<ga::Resource>,
    bytes: u64,
    host: bool,
}
impl std::ops::Deref for Allocation {
    type Target = ID3D12Resource;
    fn deref(&self) -> &ID3D12Resource {
        self.resource.resource()
    }
}
impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: sole owner, taken exactly once from Drop after any queued
        // uses have completed and never accessed again.
        let resource = unsafe { ManuallyDrop::take(&mut self.resource) };
        let _ = self.owner.allocator.borrow_mut().free_resource(resource);
        self.owner.tally.remove(self.bytes, self.host);
    }
}

pub(super) struct Slot {
    pub(super) owner: Rc<Native>,
    pub index: u32,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.owner.free_slots.borrow_mut().push(self.index);
    }
}
impl Slot {
    pub fn cpu(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: slot is uniquely reserved inside the owning view heap.
        let mut handle = unsafe { self.owner.views.GetCPUDescriptorHandleForHeapStart() };
        handle.ptr += (self.index * self.owner.stride) as usize;
        handle
    }
    pub fn gpu(&self) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        // SAFETY: this CBV/SRV/UAV heap was created shader-visible.
        let mut handle = unsafe { self.owner.views.GetGPUDescriptorHandleForHeapStart() };
        handle.ptr += u64::from(self.index * self.owner.stride);
        handle
    }
}

fn raw_uav(bytes: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                NumElements: bytes / 4,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                ..Default::default()
            },
        },
    }
}

#[derive(Clone)]
pub struct Dx12Buffer {
    pub(super) allocation: Rc<Allocation>,
    pub(super) slot: Option<Rc<Slot>>,
    pub(super) repack_slot: Option<Rc<Slot>>,
    kind: BufferKind,
    size: u32,
}
impl Buffer for Dx12Buffer {
    fn size_bytes(&self) -> u32 {
        self.size
    }
    fn kind(&self) -> BufferKind {
        self.kind
    }
}
impl Dx12Buffer {
    /// Stable raw UAV index for the lifetime of a shader-writable buffer.
    pub fn descriptor_index(&self) -> Option<u32> {
        self.slot.as_ref().map(|s| s.index)
    }
}

#[derive(Clone)]
pub struct Dx12Texture {
    pub(super) allocation: Rc<Allocation>,
    heap: ID3D12DescriptorHeap,
    format: TextureFormat,
    extent: [u32; 2],
}
impl Texture for Dx12Texture {
    fn format(&self) -> TextureFormat {
        self.format
    }
    fn extent(&self) -> [u32; 2] {
        self.extent
    }
}
impl Dx12Texture {
    pub(super) fn view(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: the texture owns one CPU descriptor at offset zero.
        unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() }
    }
    pub(super) fn state(&self) -> D3D12_RESOURCE_STATES {
        match self.format {
            TextureFormat::Rgba8Unorm => D3D12_RESOURCE_STATE_RENDER_TARGET,
            TextureFormat::Depth32Float => D3D12_RESOURCE_STATE_DEPTH_WRITE,
        }
    }
}

impl Native {
    pub(super) fn slot(self: &Rc<Self>) -> Result<Slot> {
        let index = self
            .free_slots
            .borrow_mut()
            .pop()
            .ok_or(RhiError::Driver("D3D12 view heap full"))?;
        Ok(Slot {
            owner: self.clone(),
            index,
        })
    }

    fn allocate(
        self: &Rc<Self>,
        desc: D3D12_RESOURCE_DESC,
        location: MemoryLocation,
        state: D3D12_RESOURCE_STATES,
    ) -> Result<Allocation> {
        self.allocate_with(desc, location, state, false)
    }

    fn allocate_with(
        self: &Rc<Self>,
        desc: D3D12_RESOURCE_DESC,
        location: MemoryLocation,
        state: D3D12_RESOURCE_STATES,
        committed: bool,
    ) -> Result<Allocation> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let dedicated = committed && location == MemoryLocation::GpuOnly;
        let resource_type = if dedicated {
            ga::ResourceType::Committed {
                heap_properties: &heap,
                heap_flags: D3D12_HEAP_FLAG_NONE,
            }
        } else {
            ga::ResourceType::Placed
        };
        let resource = self
            .allocator
            .borrow_mut()
            .create_resource(&ga::ResourceCreateDesc {
                name: "openbve-rhi",
                memory_location: location,
                resource_category: (&desc).into(),
                resource_desc: &desc,
                castable_formats: &[],
                clear_value: None,
                initial_state_or_layout: ga::ResourceStateOrBarrierLayout::ResourceState(state),
                resource_type: &resource_type,
            })?;
        if dedicated {
            self.prioritize_high(resource.resource());
        }
        let bytes = resource.size;
        let host = location != MemoryLocation::GpuOnly;
        self.tally.add(bytes, host);
        Ok(Allocation {
            owner: self.clone(),
            resource: ManuallyDrop::new(resource),
            bytes,
            host,
        })
    }

    /// Ask WDDM to keep committed frame storage in local VRAM ahead of
    /// normal-priority background textures and other desktop allocations.
    fn prioritize_high(&self, resource: &ID3D12Resource) {
        if let Ok(device1) = self.device.cast::<ID3D12Device1>()
            && let Ok(pageable) = resource.cast::<ID3D12Pageable>()
        {
            let objects = [Some(pageable)];
            let priorities = [D3D12_RESIDENCY_PRIORITY_HIGH];
            // SAFETY: both arrays have length 1, the committed resource owns
            // its implicit heap, and SetResidencyPriority does not retain pointers.
            unsafe {
                let _ = device1.SetResidencyPriority(1, objects.as_ptr(), priorities.as_ptr());
            }
        }
    }

    pub(super) fn bytes(
        self: &Rc<Self>,
        size: u64,
        location: MemoryLocation,
        state: D3D12_RESOURCE_STATES,
        writable: bool,
    ) -> Result<Allocation> {
        self.bytes_with(size, location, state, writable, false)
    }

    fn bytes_with(
        self: &Rc<Self>,
        size: u64,
        location: MemoryLocation,
        state: D3D12_RESOURCE_STATES,
        writable: bool,
        committed: bool,
    ) -> Result<Allocation> {
        if size == 0 || size > isize::MAX as u64 {
            return Err(RhiError::Invalid("D3D12 buffer size"));
        }
        self.allocate_with(
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: if writable {
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                } else {
                    D3D12_RESOURCE_FLAG_NONE
                },
                ..Default::default()
            },
            location,
            state,
            committed,
        )
    }

    pub(super) fn upload(self: &Rc<Self>, words: &[u32]) -> Result<Allocation> {
        let upload = self.bytes(
            size_of_val(words) as u64,
            MemoryLocation::CpuToGpu,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            false,
        )?;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: CPU-visible upload memory was allocated to this exact
        // size. No GPU reference exists yet and the CPU only writes.
        unsafe {
            upload.Map(0, Some(&D3D12_RANGE::default()), Some(&mut ptr))?;
            if ptr.is_null() {
                return Err(RhiError::Driver("D3D12 upload map"));
            }
            std::ptr::copy_nonoverlapping(
                words.as_ptr().cast::<u8>(),
                ptr.cast(),
                size_of_val(words),
            );
            upload.Unmap(0, None);
        }
        Ok(upload)
    }

    pub(super) fn buffer(self: &Rc<Self>, kind: BufferKind, words: &[u32]) -> Result<Dx12Buffer> {
        let size = validate::buffer(kind, words)?;
        let target = self.reserve(kind, size)?;
        self.write(&target, words, 0)?;
        Ok(target)
    }
    pub(super) fn vram_over_budget(&self) -> bool {
        self.adapter.as_ref().is_some_and(|adapter| {
            let mut report = crate::MemoryReport::default();
            crate::dxgi::query_memory(adapter, &mut report);
            report.over_budget()
        })
    }

    pub(super) fn rebar_copy_to_buffer(
        self: &Rc<Self>,
        target: &Dx12Buffer,
        words: &[u32],
        offset: u32,
        enqueue_only: bool,
    ) -> Result<Option<Submission>> {
        if self.rebar.borrow().is_none() {
            return Ok(None);
        }
        if self.vram_over_budget() {
            if let Some(ring) = self.rebar.borrow_mut().as_mut() {
                ring.record_fallback();
            }
            return Ok(None);
        }
        // SAFETY: `self.fence` belongs to this live device context.
        let completed = unsafe { self.fence.GetCompletedValue() };
        super::rebar::RebarRing::check_device_ok(completed)?;
        let slice = {
            let mut guard = self.rebar.borrow_mut();
            let Some(ring) = guard.as_mut() else {
                return Ok(None);
            };
            let Some(slice) = ring.write_words(completed, words, 16) else {
                return Ok(None);
            };
            slice
        };
        let resource = {
            let guard = self.rebar.borrow();
            guard
                .as_ref()
                .ok_or(RhiError::Driver("missing GPU_UPLOAD ring"))?
                .resource()
                .clone()
        };
        if enqueue_only {
            let submission = self.enqueue(|list| {
                // SAFETY: `slice` is exclusively owned in the persistent GPU_UPLOAD ring
                // until `submission.value` completes; destination lives through completion.
                unsafe {
                    list.CopyBufferRegion(
                        &**target.allocation,
                        offset.into(),
                        &resource,
                        slice.offset,
                        slice.size,
                    );
                }
                Ok(())
            })?;
            if let Some(ring) = self.rebar.borrow_mut().as_mut() {
                ring.commit(submission.value, &slice);
            }
            Ok(Some(submission))
        } else {
            self.execute(|list| {
                // SAFETY: `slice` stays valid through synchronous queue completion.
                unsafe {
                    list.CopyBufferRegion(
                        &**target.allocation,
                        offset.into(),
                        &resource,
                        slice.offset,
                        slice.size,
                    );
                }
                Ok(())
            })?;
            if let Some(ring) = self.rebar.borrow_mut().as_mut() {
                ring.reclaim(self.serial.get());
            }
            Ok(None)
        }
    }

    pub(super) fn write(
        self: &Rc<Self>,
        target: &Dx12Buffer,
        words: &[u32],
        at: u32,
    ) -> Result<()> {
        self.check(&target.allocation.owner)?;
        if self.rebar.borrow().is_some()
            && !self.vram_over_budget()
            && self.rebar_write_sync(target, words, at)?
        {
            return Ok(());
        }
        let upload = self.upload(words)?;
        self.execute(|list| {
            // SAFETY: validated range and both allocations live through completion.
            // COMMON promotes to COPY_DEST and decays after execution.
            unsafe {
                list.CopyBufferRegion(
                    &**target.allocation,
                    at.into(),
                    &*upload,
                    0,
                    size_of_val(words) as u64,
                );
            }
            Ok(())
        })
    }

    fn rebar_write_sync(
        self: &Rc<Self>,
        target: &Dx12Buffer,
        words: &[u32],
        at: u32,
    ) -> Result<bool> {
        // SAFETY: `self.fence` belongs to this live device context.
        let completed = unsafe { self.fence.GetCompletedValue() };
        super::rebar::RebarRing::check_device_ok(completed)?;
        let slice = {
            let mut guard = self.rebar.borrow_mut();
            let Some(ring) = guard.as_mut() else {
                return Ok(false);
            };
            let Some(slice) = ring.write_words(completed, words, 16) else {
                return Ok(false);
            };
            slice
        };
        let resource = {
            let guard = self.rebar.borrow();
            guard
                .as_ref()
                .ok_or(RhiError::Driver("missing GPU_UPLOAD ring"))?
                .resource()
                .clone()
        };
        self.execute(|list| {
            // SAFETY: `slice` stays valid through synchronous queue execution.
            unsafe {
                list.CopyBufferRegion(
                    &**target.allocation,
                    at.into(),
                    &resource,
                    slice.offset,
                    slice.size,
                );
            }
            Ok(())
        })?;
        if let Some(ring) = self.rebar.borrow_mut().as_mut() {
            ring.reclaim(self.serial.get());
        }
        Ok(true)
    }
    pub(super) fn reserve(self: &Rc<Self>, kind: BufferKind, size: u32) -> Result<Dx12Buffer> {
        self.reserve_with(kind, size, false)
    }

    fn reserve_with(
        self: &Rc<Self>,
        kind: BufferKind,
        size: u32,
        committed: bool,
    ) -> Result<Dx12Buffer> {
        let physical_size = if kind == BufferKind::Indirect {
            (size / 20)
                .checked_mul(48)
                .filter(|n| *n <= 1 << 30)
                .ok_or(RhiError::Invalid(
                    "indirect batch exceeds D3D12 raw UAV limit",
                ))?
        } else {
            size
        };
        let writable = kind != BufferKind::Index;
        let allocation = self.bytes_with(
            physical_size.into(),
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_COMMON,
            writable,
            committed,
        )?;
        let view = |length: u32| -> Result<Rc<Slot>> {
            let slot = self.slot()?;
            let desc = raw_uav(length);
            // SAFETY: raw descriptor spans either the visible data or the
            // entire allocation. Its slot lives until the final clone drops.
            unsafe {
                self.device
                    .CreateUnorderedAccessView(&*allocation, None, Some(&desc), slot.cpu());
            }
            Ok(Rc::new(slot))
        };
        let slot = writable.then(|| view(size)).transpose()?;
        let repack_slot = (kind == BufferKind::Indirect)
            .then(|| view(physical_size))
            .transpose()?;
        Ok(Dx12Buffer {
            allocation: Rc::new(allocation),
            slot,
            repack_slot,
            kind,
            size,
        })
    }

    pub(super) fn zeroed_storage(
        self: &Rc<Self>,
        bytes: u32,
        frames: &Frames,
    ) -> Result<Dx12Buffer> {
        let target = self.reserve_with(BufferKind::Storage, bytes, true)?;
        let slot = target
            .slot
            .as_ref()
            .ok_or(RhiError::Driver("missing storage UAV"))?;
        // ClearUnorderedAccessViewUint requires a matching CPU-only view.
        // SAFETY: one descriptor is enough, retained until the clear retires.
        let heap: ID3D12DescriptorHeap = unsafe {
            self.device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    ..Default::default()
                })?
        };
        let clear = self.enqueue(|list| {
            let resource = &**target.allocation;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            commands::transition(list, resource, common, uav);
            // SAFETY: copy one CPU-only descriptor into the unused GPU slot
            // before binding its heap. Both handles then refer to the same
            // descriptor and the resource is in UAV state until the clear.
            unsafe {
                let cpu = heap.GetCPUDescriptorHandleForHeapStart();
                self.device
                    .CreateUnorderedAccessView(resource, None, Some(&raw_uav(bytes)), cpu);
                self.device.CopyDescriptorsSimple(
                    1,
                    slot.cpu(),
                    cpu,
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                );
                list.SetDescriptorHeaps(&[Some(self.views.clone())]);
                list.ClearUnorderedAccessViewUint(slot.gpu(), cpu, resource, &[0; 4], &[]);
            }
            commands::transition(list, resource, uav, common);
            Ok(())
        })?;
        if frames.active.get() {
            frames
                .clears
                .borrow_mut()
                .push((clear, target.clone(), heap));
        }
        Ok(target)
    }

    pub(super) fn texture(
        self: &Rc<Self>,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Dx12Texture> {
        validate::texture(width, height)?;
        let (dxgi, flags, ty, state) = match format {
            TextureFormat::Rgba8Unorm => (
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            ),
            TextureFormat::Depth32Float => (
                DXGI_FORMAT_D32_FLOAT,
                D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
                D3D12_RESOURCE_STATE_DEPTH_WRITE,
            ),
        };
        let allocation = self.allocate(
            D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width.into(),
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: dxgi,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: flags,
                ..Default::default()
            },
            MemoryLocation::GpuOnly,
            state,
        )?;
        // SAFETY: typed single-subresource texture and matching heap make
        // the implicit view descriptor valid. The texture owns the heap.
        let heap = unsafe {
            let heap: ID3D12DescriptorHeap =
                self.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: ty,
                        NumDescriptors: 1,
                        ..Default::default()
                    })?;
            let handle = heap.GetCPUDescriptorHandleForHeapStart();
            match format {
                TextureFormat::Rgba8Unorm => {
                    self.device
                        .CreateRenderTargetView(&*allocation, None, handle)
                }
                TextureFormat::Depth32Float => {
                    self.device
                        .CreateDepthStencilView(&*allocation, None, handle)
                }
            }
            heap
        };
        let texture = Dx12Texture {
            allocation: Rc::new(allocation),
            heap,
            format,
            extent: [width, height],
        };
        // Placed render/depth targets must be initialized before even a read.
        self.execute(|list| {
            // SAFETY: the entire resource is in the matching write state.
            unsafe {
                match format {
                    TextureFormat::Rgba8Unorm => {
                        list.ClearRenderTargetView(texture.view(), &[0.; 4], None)
                    }
                    TextureFormat::Depth32Float => list.ClearDepthStencilView(
                        texture.view(),
                        D3D12_CLEAR_FLAG_DEPTH,
                        0.,
                        0,
                        None,
                    ),
                }
            }
            Ok(())
        })?;
        Ok(texture)
    }

    pub(super) fn readback(
        self: &Rc<Self>,
        size: u64,
        [row, pitch, lines]: [usize; 3],
        copy: impl FnOnce(&ID3D12GraphicsCommandList, &ID3D12Resource),
    ) -> Result<Vec<u8>> {
        if pitch < row || lines == 0 || size < (pitch as u64 * (lines - 1) as u64 + row as u64) {
            return Err(RhiError::Driver("invalid D3D12 readback footprint"));
        }
        let staging = self.bytes(
            size,
            MemoryLocation::GpuToCpu,
            D3D12_RESOURCE_STATE_COPY_DEST,
            false,
        )?;
        self.execute(|list| {
            copy(list, &staging);
            Ok(())
        })?;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: readback memory is CPU-readable and fence-complete. The
        // checked footprint bounds every row. Exclude unwritten pitch padding.
        unsafe {
            staging.Map(0, None, Some(&mut ptr))?;
            if ptr.is_null() {
                return Err(RhiError::Driver("D3D12 readback map"));
            }
            let mut bytes = Vec::with_capacity(lines * row);
            for line in 0..lines {
                bytes.extend_from_slice(std::slice::from_raw_parts(
                    ptr.cast::<u8>().add(line * pitch),
                    row,
                ));
            }
            staging.Unmap(0, Some(&D3D12_RANGE::default()));
            Ok(bytes)
        }
    }
}

pub(super) struct Images {
    pub slot: Slot,
    // Local allocations are retained on their owning queue. A remote
    // descriptor keeps its worker's allocation lease until the last use.
    pub(super) image: Option<Rc<Allocation>>,
    pub(super) _lease: Option<std::sync::Arc<stream::Array>>,
}

impl Native {
    fn allocate_array(self: &Rc<Self>, images: &crate::TextureArray) -> Result<Images> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: images.width.into(),
            Height: images.height,
            DepthOrArraySize: images.layers as u16,
            MipLevels: images.mip_levels as u16,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let image = self.allocate(
            desc,
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )?;
        let slot = self.array_slot(&image, images.mip_levels, images.layers)?;
        Ok(Images {
            slot,
            image: Some(Rc::new(image)),
            _lease: None,
        })
    }

    pub(super) fn array_slot(
        self: &Rc<Self>,
        image: &ID3D12Resource,
        levels: u32,
        layers: u32,
    ) -> Result<Slot> {
        let slot = self.slot()?;
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                    MipLevels: levels,
                    ArraySize: layers,
                    ..Default::default()
                },
            },
        };
        // SAFETY: the SRV describes the entire allocation and is not available
        // for binding until the final COPY_DEST transition.
        unsafe {
            self.device
                .CreateShaderResourceView(image, Some(&view), slot.cpu());
        }
        Ok(slot)
    }

    pub(super) fn upload_part(
        self: &Rc<Self>,
        part: crate::ArrayPart<'_, Dx12Array>,
        transfers: &mut stream::Transfers,
    ) -> Result<()> {
        let target = if let Some(slot) = part.target.as_ref() {
            self.check(&slot.0.slot.owner)?;
            slot
        } else {
            part.target
                .insert(Dx12Array(self.allocate_array(part.image)?))
        };
        let image = target
            .0
            .image
            .as_ref()
            .ok_or(RhiError::Invalid("remote texture upload"))?;
        let mut size = 0u64;
        let layouts: Vec<_> = part
            .regions
            .iter()
            .map(|region| {
                let offset =
                    size.next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT));
                let pitch = (4 * region.width).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
                size = offset + u64::from(pitch) * u64::from(region.height);
                D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: offset,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: region.width,
                        Height: region.height,
                        Depth: 1,
                        RowPitch: pitch,
                    },
                }
            })
            .collect();
        let staging = transfers.staging(self, size)?;
        let mut ptr = std::ptr::null_mut();
        // SAFETY: validated tightly packed RGBA8 mip data in D3D subresource order.
        // Each footprint includes pitch padding and ends within the mapping.
        unsafe {
            staging.Map(0, Some(&D3D12_RANGE::default()), Some(&mut ptr))?;
            if ptr.is_null() {
                return Err(RhiError::Driver("D3D12 image map"));
            }
            let mut offset = 0;
            for layout in &layouts {
                let row = layout.Footprint.Width as usize * 4;
                for y in 0..layout.Footprint.Height as usize {
                    let dest = layout.Offset as usize + y * layout.Footprint.RowPitch as usize;
                    std::ptr::copy_nonoverlapping(
                        part.data.as_ptr().add(offset),
                        ptr.cast::<u8>().add(dest),
                        row,
                    );
                    offset += row;
                }
            }
            staging.Unmap(0, None);
        }
        let submission = self.enqueue(|list| {
            for (region, &layout) in part.regions.iter().zip(&layouts) {
                let mut src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some((*staging).clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: layout,
                    },
                };
                let mut dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some((**image).clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: region.sub,
                    },
                };
                // SAFETY: each footprint was computed for the corresponding subresource.
                // Transfers retains both allocations until the fence completes.
                unsafe {
                    list.CopyTextureRegion(&dst, 0, region.y, 0, &src, None);
                    ManuallyDrop::drop(&mut dst.pResource);
                    ManuallyDrop::drop(&mut src.pResource);
                }
            }
            if part.last {
                commands::transition(
                    list,
                    image,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                );
            }
            Ok(())
        })?;
        transfers.push(submission, staging, image.clone());
        Ok(())
    }
}
