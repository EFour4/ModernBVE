use super::*;
use windows::Win32::Foundation::RECT;

pub struct Dx12Encoder {
    owner: Rc<Native>,
    commands: Vec<Command>,
    // Includes the descriptor slot, build inputs, and every referenced BLAS.
    pub(super) ray_scene: Option<Dx12Tlas>,
}

enum Command {
    Mark(crate::profile::Pass),
    Copy(Dx12Buffer, u32, Dx12Buffer, u32, u32),
    Dispatch(Dx12Pipeline, Dx12Buffer, [u32; 3]),
    Draw(Draw),
}
struct Draw {
    repack: ID3D12PipelineState,
    repack_view: D3D12_GPU_DESCRIPTOR_HANDLE,
    pipeline: Dx12Pipeline,
    color: Dx12Texture,
    depth: Dx12Texture,
    indices: Dx12Buffer,
    arguments: Dx12Buffer,
    count: Option<Dx12Buffer>,
}

impl Dx12Encoder {
    pub(super) fn new(owner: Rc<Native>) -> Self {
        Self {
            owner,
            commands: vec![],
            ray_scene: None,
        }
    }

    fn draw(
        &mut self,
        pipeline: &Dx12Pipeline,
        color: &Dx12Texture,
        depth: &Dx12Texture,
        indices: &Dx12Buffer,
        arguments: &Dx12Buffer,
        count: Option<&Dx12Buffer>,
    ) -> Result<()> {
        for owner in [
            &pipeline.owner,
            &color.allocation.owner,
            &depth.allocation.owner,
            &indices.allocation.owner,
            &arguments.allocation.owner,
        ] {
            self.owner.check(owner)?;
        }
        validate::draw(pipeline, color, depth, indices, arguments)?;
        if let Some(c) = count {
            self.owner.check(&c.allocation.owner)?;
            if c.kind() != BufferKind::Storage {
                return Err(RhiError::Invalid("expected a storage count buffer"));
            }
        }
        self.commands.push(Command::Draw(Draw {
            repack: self.owner.repack_pipeline()?,
            repack_view: arguments
                .repack_slot
                .as_ref()
                .ok_or(RhiError::Invalid("missing indirect view"))?
                .gpu(),
            pipeline: pipeline.clone(),
            color: color.clone(),
            depth: depth.clone(),
            indices: indices.clone(),
            arguments: arguments.clone(),
            count: count.cloned(),
        }));
        Ok(())
    }
}

impl CountedEncoder<Dx12Device> for Dx12Encoder {
    fn draw_indexed_indirect_count(
        &mut self,
        pipeline: &Dx12Pipeline,
        color: &Dx12Texture,
        depth: &Dx12Texture,
        indices: &Dx12Buffer,
        arguments: &Dx12Buffer,
        count: &Dx12Buffer,
    ) -> Result<()> {
        self.draw(pipeline, color, depth, indices, arguments, Some(count))
    }
}

impl CommandEncoder<Dx12Device> for Dx12Encoder {
    fn mark(&mut self, pass: crate::profile::Pass) {
        crate::profile::switch(pass);
        self.commands.push(Command::Mark(pass));
    }
    fn copy_words(
        &mut self,
        src: &Dx12Buffer,
        from: u32,
        dst: &Dx12Buffer,
        to: u32,
        count: u32,
    ) -> Result<()> {
        self.owner.check(&src.allocation.owner)?;
        self.owner.check(&dst.allocation.owner)?;
        validate::copy_words(
            src,
            from,
            dst,
            to,
            count,
            Rc::ptr_eq(&src.allocation, &dst.allocation),
        )?;
        self.commands.push(Command::Copy(
            src.clone(),
            from * 4,
            dst.clone(),
            to * 4,
            count * 4,
        ));
        Ok(())
    }
    fn dispatch(
        &mut self,
        pipeline: &Dx12Pipeline,
        storage: &Dx12Buffer,
        groups: [u32; 3],
    ) -> Result<()> {
        self.owner.check(&pipeline.owner)?;
        self.owner.check(&storage.allocation.owner)?;
        validate::dispatch(pipeline, storage, groups)?;
        self.commands
            .push(Command::Dispatch(pipeline.clone(), storage.clone(), groups));
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        pipeline: &Dx12Pipeline,
        color: &Dx12Texture,
        depth: &Dx12Texture,
        indices: &Dx12Buffer,
        arguments: &Dx12Buffer,
    ) -> Result<()> {
        self.draw(pipeline, color, depth, indices, arguments, None)
    }
}

pub(super) fn transition(
    list: &ID3D12GraphicsCommandList,
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) {
    let mut barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    };
    // SAFETY: each command restores its entry states. The transition is
    // the active union field and the temporary COM reference is balanced.
    unsafe {
        list.ResourceBarrier(std::slice::from_ref(&barrier));
        ManuallyDrop::drop(&mut (*barrier.Anonymous.Transition).pResource);
    }
}

impl Draw {
    fn record(&self, list: &ID3D12GraphicsCommandList) {
        let native = &self.pipeline.owner;
        let [w, h] = self.color.extent();
        let rtv = self.color.view();
        let dsv = self.depth.view();
        let args = &**self.arguments.allocation;
        let count = self.count.as_ref().map(|c| &**c.allocation);
        let index = &**self.indices.allocation;
        let capacity = self.arguments.size_bytes() / (IndexedIndirect::WORDS as u32 * 4);
        transition(
            list,
            args,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        );
        // SAFETY: the private descriptor spans the complete allocation.
        // Each work item reads one source and writes one disjoint record.
        unsafe {
            let groups = capacity.div_ceil(64);
            list.SetComputeRootSignature(&native.root);
            list.SetPipelineState(&self.repack);
            list.SetComputeRootDescriptorTable(0, self.repack_view);
            list.Dispatch(groups.min(65535), groups.div_ceil(65535), 1);
        }
        transition(
            list,
            args,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
        );
        transition(
            list,
            index,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_INDEX_BUFFER,
        );
        if let Some(buffer) = count {
            transition(
                list,
                buffer,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
            );
        }
        // SAFETY: checked matching dimensions, typed depth/color attachments,
        // validated buffer roles and complete packed records. All cloned
        // resources stay live in the encoder through fence completion.
        unsafe {
            list.SetGraphicsRootSignature(&native.root);
            list.SetPipelineState(&self.pipeline.state);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                Width: w as f32,
                Height: h as f32,
                MaxDepth: 1.,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[RECT {
                right: w as i32,
                bottom: h as i32,
                ..Default::default()
            }]);
            list.OMSetRenderTargets(1, Some(&rtv), false, Some(&dsv));
            list.ClearRenderTargetView(rtv, &[0.; 4], None);
            list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 0., 0, None);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: index.GetGPUVirtualAddress(),
                SizeInBytes: self.indices.size_bytes(),
                Format: DXGI_FORMAT_R32_UINT,
            }));
            list.ExecuteIndirect(
                &native.signature,
                capacity,
                args,
                u64::from(self.arguments.size_bytes()),
                count,
                0,
            );
        }
        for buffer in [Some(args), count].into_iter().flatten() {
            transition(
                list,
                buffer,
                D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
                D3D12_RESOURCE_STATE_COMMON,
            );
        }
        transition(
            list,
            index,
            D3D12_RESOURCE_STATE_INDEX_BUFFER,
            D3D12_RESOURCE_STATE_COMMON,
        );
    }
}

impl Queue<Dx12Device> for Dx12Queue {
    fn submit(&self, encoder: Dx12Encoder) -> Result<()> {
        self.0.check(&encoder.owner)?;
        let record = |list: &ID3D12GraphicsCommandList| {
            // SAFETY: the single global view heap is shader-visible, used
            // before either directly-indexed root signature is bound.
            unsafe {
                list.SetDescriptorHeaps(&[Some(self.0.views.clone())]);
            }
            for cmd in &encoder.commands {
                match cmd {
                    Command::Mark(pass) => {
                        if let Some(q) = self.0.timestamps.borrow().upgrade() {
                            q.mark(list, Some(*pass));
                        }
                    }
                    Command::Copy(src, from, dst, to, len) => {
                        let buffers = [
                            (&src.allocation, D3D12_RESOURCE_STATE_COPY_SOURCE),
                            (&dst.allocation, D3D12_RESOURCE_STATE_COPY_DEST),
                        ];
                        for (buffer, state) in buffers {
                            transition(list, buffer, D3D12_RESOURCE_STATE_COMMON, state);
                        }
                        // SAFETY: the recorded live buffers are distinct, in copy states and bounds checked.
                        unsafe {
                            list.CopyBufferRegion(
                                &**dst.allocation,
                                u64::from(*to),
                                &**src.allocation,
                                u64::from(*from),
                                u64::from(*len),
                            );
                        }
                        for (buffer, state) in buffers {
                            transition(list, buffer, state, D3D12_RESOURCE_STATE_COMMON);
                        }
                    }
                    Command::Draw(draw) => draw.record(list),
                    Command::Dispatch(pipeline, storage, [x, y, z]) => {
                        let slot = storage
                            .slot
                            .as_ref()
                            .ok_or(RhiError::Invalid("missing UAV"))?;
                        transition(
                            list,
                            &storage.allocation,
                            D3D12_RESOURCE_STATE_COMMON,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        );
                        // SAFETY: slot references this storage's raw UAV in
                        // the currently bound heap with the matching layout.
                        unsafe {
                            list.SetComputeRootSignature(&self.0.root);
                            list.SetPipelineState(&pipeline.state);
                            list.SetComputeRootDescriptorTable(0, slot.gpu());
                            if let Some(images) = &pipeline.images {
                                for (image, root) in
                                    images.iter().zip(std::iter::once(3).chain(5..))
                                {
                                    list.SetComputeRootDescriptorTable(root, image.slot.gpu());
                                }
                            }
                            if let Some(scene) = &encoder.ray_scene {
                                list.SetComputeRoot32BitConstant(2, scene.descriptor_index(), 0);
                            }
                            list.Dispatch(*x, *y, *z);
                        }
                        // Leaving UAV state orders successive writes.
                        transition(
                            list,
                            &storage.allocation,
                            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                            D3D12_RESOURCE_STATE_COMMON,
                        );
                    }
                }
            }
            Ok(())
        };
        if !self.1.active.get() {
            return self.0.execute(record);
        }
        let mut pending = self.1.pending.borrow_mut();
        // Retain the complete raster, trace and resolve batches of both
        // frames. Bound the queue even if DXGI skips an occluded present.
        // SAFETY: all entries reference this queue's timeline fence.
        let done = unsafe { self.0.fence.GetCompletedValue() };
        while pending.len() >= 6 || pending.front().is_some_and(|(s, _)| s.value <= done) {
            pending.pop_front();
        }
        pending.push_back((self.0.enqueue(record)?, encoder));
        Ok(())
    }

    fn read_buffer(&self, buffer: &Dx12Buffer) -> Result<Vec<u32>> {
        self.0.check(&buffer.allocation.owner)?;
        let size = u64::from(buffer.size_bytes());
        let bytes = self
            .0
            .readback(size, [size as usize, size as usize, 1], |list, dest| {
                // SAFETY: the source promotes from COMMON to COPY_SOURCE and
                // destination has the same size in a readback heap.
                unsafe {
                    list.CopyBufferRegion(dest, 0, &**buffer.allocation, 0, size);
                }
            })?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect())
    }

    fn read_texture(&self, texture: &Dx12Texture) -> Result<Vec<u8>> {
        self.0.check(&texture.allocation.owner)?;
        let source = &**texture.allocation;
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut size = 0;
        // SAFETY: one subresource, one writable footprint and byte count.
        unsafe {
            self.0.device.GetCopyableFootprints(
                &source.GetDesc(),
                0,
                1,
                0,
                Some(&mut footprint),
                None,
                None,
                Some(&mut size),
            );
        }
        let row = texture.extent()[0] as usize * 4;
        let pitch = footprint.Footprint.RowPitch as usize;
        self.0.readback(
            size,
            [row, pitch, texture.extent()[1] as usize],
            |list, dest| {
                transition(
                    list,
                    source,
                    texture.state(),
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                );
                let mut src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(source.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let mut dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(dest.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: footprint,
                    },
                };
                // SAFETY: whole-resource copy using the driver's own footprint.
                // Both temporary COM clones are released after recording.
                unsafe {
                    list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                    ManuallyDrop::drop(&mut src.pResource);
                    ManuallyDrop::drop(&mut dst.pResource);
                }
                transition(
                    list,
                    source,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    texture.state(),
                );
            },
        )
    }
}
