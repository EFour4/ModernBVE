//! DXR 1.1 triangle and instance builds on the direct queue.
use super::resources::{Allocation, Slot};
use super::*;
use crate::{AccelerationDevice, Instance};
use gpu_allocator::MemoryLocation;

#[derive(Clone)]
pub struct Dx12Blas(Rc<BlasData>);

struct BlasData {
    // Field order matters on early drop. Wait for the copy first, then
    // release the uncompressed source and finally its destination.
    pending: RefCell<Option<Rc<Pending>>>,
    offset: u64,
    allocation: Rc<Allocation>,
    topology: Option<(usize, Box<[u32]>)>,
}

// The queue fence retires before the referenced input and scratch allocations.
type Pending = (Submission, Vec<Rc<Allocation>>);

fn barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER::default()),
        },
        ..Default::default()
    }
}

#[derive(Clone)]
pub struct Dx12Tlas {
    _build: Option<Rc<Pending>>,
    allocation: Rc<Allocation>,
    slot: Rc<Slot>,
    _geometry: Rc<Vec<Dx12Blas>>,
}

impl Dx12Tlas {
    /// Native acceleration structure SRV in this device's shader-visible heap.
    pub fn descriptor_index(&self) -> u32 {
        self.slot.index
    }
    pub fn gpu_address(&self) -> u64 {
        // SAFETY: backing allocation is a live bottom-aligned DXR buffer.
        unsafe { self.allocation.GetGPUVirtualAddress() }
    }
}

impl Dx12Device {
    #[cfg(test)]
    pub(crate) fn probe(&self, tlas: &Dx12Tlas, shader: &[u8]) -> Result<Vec<u32>> {
        self.0.check(&tlas.allocation.owner)?;
        let pipeline = self.0.compute_bytecode(shader)?;
        let output =
            self.create_buffer(BufferKind::Storage, &[tlas.descriptor_index(), 0, 0, 0])?;
        let mut encoder = self.create_encoder();
        encoder.dispatch(&pipeline, &output, [1; 3])?;
        self.queue().submit(encoder)?;
        self.queue().read_buffer(&output)
    }

    fn dxr(&self) -> Result<ID3D12Device5> {
        if self.0.caps.ray_tracing != RayTracingTier::InlineRayQuery {
            return Err(RhiError::UnsupportedRayTracing);
        }
        Ok(self.0.device.cast()?)
    }

    fn build(
        &self,
        device: &ID3D12Device5,
        mut inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
        refit: Option<&Rc<Allocation>>,
        compact_size: Option<&Allocation>,
        queued: Option<&mut Option<Pending>>,
    ) -> Result<Rc<Allocation>> {
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: inputs reference one live triangle descriptor or the
        // complete array of resident instance data supplied by our builders.
        unsafe {
            device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
        }
        if info.ResultDataMaxSizeInBytes == 0 {
            return Err(RhiError::Driver("DXR rejected acceleration structure"));
        }
        let (result, scratch_size) = if let Some(previous) = refit {
            inputs.Flags |= D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE;
            (previous.clone(), info.UpdateScratchDataSizeInBytes)
        } else {
            (
                Rc::new(self.0.bytes(
                    info.ResultDataMaxSizeInBytes,
                    MemoryLocation::GpuOnly,
                    D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
                    true,
                )?),
                info.ScratchDataSizeInBytes,
            )
        };
        let scratch = self.0.bytes(
            scratch_size.max(256),
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            true,
        )?;
        let record = |list: &ID3D12GraphicsCommandList| {
            let list: ID3D12GraphicsCommandList4 = list.cast()?;
            // SAFETY: inputs, scratch, result and optional 8-byte postbuild
            // UAV survive the submission fence. Refit is in-place on an
            // exclusively held BLAS with matching flags and topology.
            unsafe {
                let post = compact_size.map(|size| {
                    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                        DestBuffer: size.GetGPUVirtualAddress(),
                        InfoType:
                            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
                    }
                });
                list.BuildRaytracingAccelerationStructure(
                    &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                        DestAccelerationStructureData: result.GetGPUVirtualAddress(),
                        Inputs: inputs,
                        SourceAccelerationStructureData: refit
                            .map_or(0, |source| source.GetGPUVirtualAddress()),
                        ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
                    },
                    post.as_ref().map(std::slice::from_ref),
                );
                list.ResourceBarrier(&[barrier()]);
            }
            Ok(())
        };
        if let Some(pending) = queued {
            *pending = Some((self.0.enqueue(record)?, vec![Rc::new(scratch)]));
        } else {
            self.0.execute(record)?;
        }
        Ok(result)
    }
    fn triangles(
        &self,
        vertices: &[[f32; 3]],
        indices: &[u32],
        flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
        refit: Option<&Rc<Allocation>>,
        compact_size: Option<&Allocation>,
        queued: Option<(bool, &mut Option<Pending>)>,
    ) -> Result<Rc<Allocation>> {
        let device = self.dxr()?;
        validate::blas(vertices, indices)?;
        let mut packed = Vec::with_capacity(vertices.len() * 3 + indices.len());
        packed.extend(vertices.iter().flatten().map(|v| v.to_bits()));
        let index_offset = packed.len() as u64 * 4;
        packed.extend_from_slice(indices);

        let ring_slice = if self.0.rebar.borrow().is_some() && !self.0.vram_over_budget() {
            // SAFETY: `self.0.fence` belongs to this live device context.
            let completed = unsafe { self.0.fence.GetCompletedValue() };
            super::rebar::RebarRing::check_device_ok(completed)?;
            self.0
                .rebar
                .borrow_mut()
                .as_mut()
                .and_then(|ring| ring.write_words(completed, &packed, 16))
        } else {
            None
        };

        let (fallback_upload, base_va) = if let Some(slice) = &ring_slice {
            (None, slice.gpu_va)
        } else {
            let upload = Rc::new(self.0.upload(&packed)?);
            // SAFETY: `upload` is a live buffer in GENERIC_READ covering vertices and indices.
            let va = unsafe { upload.GetGPUVirtualAddress() };
            (Some(upload), va)
        };
        let triangles = D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
            Transform3x4: 0,
            IndexFormat: DXGI_FORMAT_R32_UINT,
            VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
            IndexCount: indices.len() as u32,
            VertexCount: vertices.len() as u32,
            IndexBuffer: base_va + index_offset,
            VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                StartAddress: base_va,
                StrideInBytes: 12,
            },
        };
        let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: if matches!(queued, Some((false, _))) {
                D3D12_RAYTRACING_GEOMETRY_FLAG_NONE
            } else {
                D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE
            },
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: triangles,
            },
        };
        let mut pending = queued.map(|(_, slot)| slot);
        let result = self.build(
            &device,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: flags,
                NumDescs: 1,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: &geometry,
                },
            },
            refit,
            compact_size,
            pending.as_deref_mut(),
        )?;
        if let Some(slice) = ring_slice {
            if let Some(Some((sub, _))) = pending.as_deref() {
                if let Some(ring) = self.0.rebar.borrow_mut().as_mut() {
                    ring.commit(sub.value, &slice);
                }
            } else if let Some(ring) = self.0.rebar.borrow_mut().as_mut() {
                ring.reclaim(self.0.serial.get());
            }
        }
        if let (Some(upload), Some(Some((_, inputs)))) = (fallback_upload, pending) {
            inputs.push(upload);
        }
        Ok(result)
    }
}

const DYNAMIC: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS =
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE;

impl AccelerationDevice for Dx12Device {
    type Blas = Dx12Blas;
    type Tlas = Dx12Tlas;

    fn build_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        let allocation = self.triangles(
            vertices,
            indices,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            None,
            None,
            None,
        )?;
        Ok(Dx12Blas(Rc::new(BlasData {
            offset: 0,
            pending: RefCell::default(),
            allocation,
            topology: None,
        })))
    }

    fn poll_blas(&self, blas: &Self::Blas) -> Result<bool> {
        self.0.check(&blas.0.allocation.owner)?;
        let mut pending = blas.0.pending.borrow_mut();
        if let Some((submission, _)) = pending.as_deref() {
            // SAFETY: the live submission retains its own completion fence.
            if unsafe { submission.fence.GetCompletedValue() } < submission.value {
                return Ok(false);
            }
        }
        pending.take();
        Ok(true)
    }
    fn enqueue_blas(
        &self,
        vertices: &[[f32; 3]],
        indices: &[u32],
        opaque: bool,
    ) -> Result<Self::Blas> {
        let mut pending = None;
        let allocation = self.triangles(
            vertices,
            indices,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            None,
            None,
            Some((opaque, &mut pending)),
        )?;
        Ok(Dx12Blas(Rc::new(BlasData {
            offset: 0,
            pending: RefCell::new(pending.map(Rc::new)),
            allocation,
            topology: None,
        })))
    }
    fn enqueue_batch(&self, meshes: &[crate::BlasInput<'_>]) -> Result<Vec<Self::Blas>> {
        if meshes.is_empty() {
            return Ok(Vec::new());
        }
        let device = self.dxr()?;
        let mut words = Vec::new();
        let mut offsets = Vec::with_capacity(meshes.len());
        for mesh in meshes {
            validate::blas(mesh.vertices, mesh.indices)?;
            let vertex = words.len() as u64 * 4;
            words.extend(mesh.vertices.iter().flatten().map(|v| v.to_bits()));
            offsets.push((vertex, words.len() as u64 * 4));
            words.extend_from_slice(mesh.indices);
        }
        let ring_slice = if self.0.rebar.borrow().is_some() && !self.0.vram_over_budget() {
            // SAFETY: `self.0.fence` belongs to this live device context.
            let completed = unsafe { self.0.fence.GetCompletedValue() };
            super::rebar::RebarRing::check_device_ok(completed)?;
            self.0
                .rebar
                .borrow_mut()
                .as_mut()
                .and_then(|ring| ring.write_words(completed, &words, 16))
        } else {
            None
        };
        let (fallback_upload, base) = if let Some(slice) = &ring_slice {
            (None, slice.gpu_va)
        } else {
            let upload = Rc::new(self.0.upload(&words)?);
            // SAFETY: upload contains the checked vertices and indices in consecutive
            // 4-byte aligned spans. No input ranges extend outside the resource.
            let va = unsafe { upload.GetGPUVirtualAddress() };
            (Some(upload), va)
        };
        let geometry: Vec<_> = meshes
            .iter()
            .zip(offsets)
            .map(|(mesh, (v, i))| D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: if mesh.opaque {
                    D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE
                } else {
                    D3D12_RAYTRACING_GEOMETRY_FLAG_NONE
                },
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        Transform3x4: 0,
                        IndexFormat: DXGI_FORMAT_R32_UINT,
                        VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                        IndexCount: mesh.indices.len() as u32,
                        VertexCount: mesh.vertices.len() as u32,
                        IndexBuffer: base + i,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: base + v,
                            StrideInBytes: 12,
                        },
                    },
                },
            })
            .collect();
        let mut jobs = Vec::with_capacity(geometry.len());
        let mut results = 0_u64;
        let mut temporary = 0_u64;
        let reserve = |at: &mut u64, bytes: u64| -> Result<()> {
            let alignment = u64::from(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT);
            *at = at
                .checked_add(bytes)
                .and_then(|n| n.checked_next_multiple_of(alignment))
                .ok_or(RhiError::Invalid("DXR page batch size"))?;
            Ok(())
        };
        for item in &geometry {
            let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
                NumDescs: 1,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: item,
                },
            };
            let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            // SAFETY: geometry remains immutable and live through command recording.
            unsafe {
                device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
            }
            if info.ResultDataMaxSizeInBytes == 0 {
                return Err(RhiError::Driver("invalid DXR page input"));
            }
            jobs.push((inputs, results, temporary));
            reserve(&mut results, info.ResultDataMaxSizeInBytes)?;
            reserve(&mut temporary, info.ScratchDataSizeInBytes.max(256))?;
        }
        let allocation = Rc::new(self.0.bytes(
            results,
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            true,
        )?);
        let scratch = Rc::new(self.0.bytes(
            temporary,
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            true,
        )?);
        let submission = self.0.enqueue(|list| {
            let list: ID3D12GraphicsCommandList4 = list.cast()?;
            // SAFETY: disjoint aligned AS and scratch spans use driver prebuild
            // sizes. The last batch reference retires the fence before freeing
            // any shared inputs, scratch or result storage.
            unsafe {
                for &(inputs, offset, temp) in &jobs {
                    list.BuildRaytracingAccelerationStructure(
                        &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                            DestAccelerationStructureData: allocation.GetGPUVirtualAddress()
                                + offset,
                            Inputs: inputs,
                            SourceAccelerationStructureData: 0,
                            ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress() + temp,
                        },
                        None,
                    );
                }
                list.ResourceBarrier(&[barrier()]);
            }
            Ok(())
        })?;
        if let Some(slice) = ring_slice
            && let Some(ring) = self.0.rebar.borrow_mut().as_mut()
        {
            ring.commit(submission.value, &slice);
        }
        let mut retained = Vec::with_capacity(2);
        if let Some(upload) = fallback_upload {
            retained.push(upload);
        }
        retained.push(scratch);
        let pending = Rc::new((submission, retained));
        Ok(jobs
            .into_iter()
            .map(|(_, offset, _)| {
                Dx12Blas(Rc::new(BlasData {
                    pending: RefCell::new(Some(pending.clone())),
                    offset,
                    allocation: allocation.clone(),
                    topology: None,
                }))
            })
            .collect())
    }
    fn build_streamed_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        self.dxr()?;
        let size = self.0.bytes(
            8,
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            true,
        )?;
        let source = self.triangles(
            vertices,
            indices,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE
                | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
            None,
            Some(&size),
            None,
        )?;
        let bytes = self.0.readback(8, [8, 8, 1], |list, dest| {
            commands::transition(
                list,
                &size,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            );
            // SAFETY: both buffers span exactly the 64-bit compacted size.
            unsafe {
                list.CopyBufferRegion(dest, 0, &*size, 0, 8);
            }
        })?;
        let length = u64::from_le_bytes(
            bytes
                .try_into()
                .map_err(|_| RhiError::Driver("DXR compacted size"))?,
        );
        let allocation = Rc::new(self.0.bytes(
            length,
            MemoryLocation::GpuOnly,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            true,
        )?);
        let copy = self.0.enqueue(|list| {
            let list: ID3D12GraphicsCommandList4 = list.cast()?;
            // SAFETY: BLAS retains both AS allocations through the copy
            // fence. The barrier orders subsequent TLAS builds on this queue.
            unsafe {
                list.CopyRaytracingAccelerationStructure(
                    allocation.GetGPUVirtualAddress(),
                    source.GetGPUVirtualAddress(),
                    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
                );
                list.ResourceBarrier(&[barrier()]);
            }
            Ok(())
        })?;
        Ok(Dx12Blas(Rc::new(BlasData {
            offset: 0,
            pending: RefCell::new(Some(Rc::new((copy, vec![source])))),
            allocation,
            topology: None,
        })))
    }

    fn build_dynamic_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        let allocation = self.triangles(vertices, indices, DYNAMIC, None, None, None)?;
        Ok(Dx12Blas(Rc::new(BlasData {
            offset: 0,
            pending: RefCell::default(),
            allocation,
            topology: Some((vertices.len(), indices.into())),
        })))
    }

    fn update_blas(
        &self,
        blas: &mut Self::Blas,
        vertices: &[[f32; 3]],
        indices: &[u32],
    ) -> Result<()> {
        self.0.check(&blas.0.allocation.owner)?;
        if !matches!(&blas.0.topology, Some((n, old)) if *n == vertices.len() && old.as_ref() == indices)
        {
            return Err(RhiError::Invalid(
                "DXR refit requires matching dynamic topology",
            ));
        }
        if let Some(data) = Rc::get_mut(&mut blas.0) {
            self.triangles(
                vertices,
                indices,
                DYNAMIC,
                Some(&data.allocation),
                None,
                None,
            )?;
        } else {
            // A retained TLAS must keep observing the old bounds.
            *blas = self.build_dynamic_blas(vertices, indices)?;
        }
        Ok(())
    }

    fn prepare_rays(&self) -> Result<()> {
        self.0.ray_pipeline().map(drop)
    }
    fn trace_rays(
        &self,
        tlas: &Self::Tlas,
        storage: &Self::Buffer,
        groups: [u32; 3],
    ) -> Result<()> {
        self.0.check(&tlas.allocation.owner)?;
        if storage.kind() != BufferKind::Storage || storage.size_bytes() < 16 || groups[2] != 1 {
            return Err(RhiError::Invalid("invalid DXR dispatch"));
        }
        let pipeline = self.0.ray_pipeline()?;
        let mut encoder = self.create_encoder();
        encoder.ray_scene = Some(tlas.clone());
        encoder.dispatch(&pipeline, storage, groups)?;
        self.queue().submit(encoder)
    }

    fn build_tlas(&self, instances: &[Instance<'_, Self::Blas>]) -> Result<Self::Tlas> {
        let device = self.dxr()?;
        validate::tlas(instances)?;
        let mut records = Vec::with_capacity(instances.len() * 16);
        let mut geometry = Vec::with_capacity(instances.len());
        for i in instances {
            self.0.check(&i.blas.0.allocation.owner)?;
            geometry.push(i.blas.clone());
            // SAFETY: retained BLAS belongs to this device and the queue
            // orders compaction before this TLAS build.
            let address = unsafe { i.blas.0.allocation.GetGPUVirtualAddress() } + i.blas.0.offset;
            // D3D12_RAYTRACING_INSTANCE_DESC, with zero hit group and flags.
            records.extend(i.transform.iter().flatten().map(|v| v.to_bits()));
            records.extend([
                i.id | u32::from(i.mask) << 24,
                0,
                address as u32,
                (address >> 32) as u32,
            ]);
        }
        // Reserve the descriptor before enqueuing. Slot exhaustion must not
        // release a TLAS destination still referenced by an in-flight build.
        let slot = self.0.slot()?;
        let upload = self.0.upload(&records)?;
        // SAFETY: upload contains exactly one 64-byte record per instance.
        let address = unsafe { upload.GetGPUVirtualAddress() };
        let mut pending = None;
        let allocation = self.build(
            &device,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
                Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
                NumDescs: instances.len() as u32,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    InstanceDescs: address,
                },
            },
            None,
            None,
            self.3.active.get().then_some(&mut pending),
        )?;
        if let Some((_, resources)) = &mut pending {
            // The direct queue orders BLAS builds, TLAS build and ray queries.
            // Retain the instance upload alongside scratch until its fence.
            resources.push(Rc::new(upload));
        } else {
            for blas in &geometry {
                blas.0.pending.take();
            }
        }
        // SAFETY: DXR SRVs take a null resource and point directly to
        // the TLAS GPU address retained by this slot's owner.
        unsafe {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV {
                        Location: allocation.GetGPUVirtualAddress(),
                    },
                },
            };
            device.CreateShaderResourceView(None, Some(&desc), slot.cpu());
        }
        Ok(Dx12Tlas {
            _build: pending.map(Rc::new),
            allocation,
            slot: Rc::new(slot),
            _geometry: Rc::new(geometry),
        })
    }
}

#[test]
fn dxr_stream_compaction_and_in_place_refits() -> Result<()> {
    let device = Dx12Device::new_with_validation(AdapterPreference::Auto)?;
    eprintln!("DXR validation active: {}", device.validation_enabled());
    if device.capabilities().ray_tracing != RayTracingTier::InlineRayQuery {
        eprintln!("Skipping DXR compaction and refits on a non-RT adapter");
        return Ok(());
    }
    let triangle = |z| [[-1., -1., z], [1., -1., z], [0., 1., z]];
    let indices = [0, 1, 2];
    // A streamed block may be evicted before the first visible frame.
    drop(device.build_streamed_blas(&triangle(9.), &indices)?);
    let route = device.build_streamed_blas(&triangle(4.), &indices)?;
    assert!(route.0.pending.borrow().is_some());
    let mut moving = device.build_dynamic_blas(&triangle(2.), &indices)?;
    let original = Rc::as_ptr(&moving.0.allocation);
    assert!(
        device
            .update_blas(&mut moving, &triangle(2.), &[1, 0, 2])
            .is_err()
    );
    // The frontmost hit changes twice, while the pooled allocation stays fixed.
    for (z, id, distance) in [(2., 1, 2.0f32), (6., 2, 4.), (1., 1, 1.)] {
        device.update_blas(&mut moving, &triangle(z), &indices)?;
        assert_eq!(Rc::as_ptr(&moving.0.allocation), original);
        let tlas = device.build_tlas(&[(&moving, 1), (&route, 2)].map(|(blas, id)| Instance {
            blas,
            id,
            mask: 255,
            transform: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
        }))?;
        assert!(route.0.pending.borrow().is_none());
        let mut shared = moving.clone();
        device.update_blas(&mut shared, &triangle(3.), &indices)?;
        assert_ne!(Rc::as_ptr(&shared.0.allocation), original);
        let mut words = [0; 24];
        words[1] = 1;
        words[2] = 1;
        words[14] = 1;
        words[15] = 16;
        words[22] = 1.0f32.to_bits();
        words[23] = 10.0f32.to_bits();
        let storage = device.create_buffer(BufferKind::Storage, &words)?;
        device.trace_rays(&tlas, &storage, [1; 3])?;
        let result = device.queue().read_buffer(&storage)?;
        assert_eq!(&result[16..18], &[id, distance.to_bits()]);
    }
    // Drive the interactive path past its queue cap. Drop the caller's
    // acceleration structures immediately, before any synchronous read.
    crate::PresentDevice::begin_render(&device)?;
    let mut outputs = Vec::new();
    for id in 0..8 {
        let tlas = device.build_tlas(&[Instance {
            blas: &route,
            id,
            mask: 255,
            transform: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
        }])?;
        let mut words = [0; 24];
        words[1] = 1;
        words[2] = 1;
        words[14] = 1;
        words[15] = 16;
        words[22] = 1.0f32.to_bits();
        words[23] = 10.0f32.to_bits();
        let storage = device.create_buffer(BufferKind::Storage, &words)?;
        device.trace_rays(&tlas, &storage, [1; 3])?;
        outputs.push((storage, id));
    }
    drop(route);
    for (storage, id) in outputs {
        let result = device.queue().read_buffer(&storage)?;
        assert_eq!(&result[16..18], &[id, 4.0f32.to_bits()]);
    }
    Ok(())
}
