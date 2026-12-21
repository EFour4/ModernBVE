use super::{Native, VulkanDevice, resources::Raw};
use crate::{AccelerationDevice, Instance, Result, RhiError, validate};
use ash::vk::BuildAccelerationStructureFlagsKHR as BuildFlags;
use ash::{khr, vk};
use gpu_allocator::MemoryLocation;
use std::{cell::Cell, rc::Rc};
mod compact;

pub(super) struct RayTracing {
    api: khr::acceleration_structure::Device,
    scratch_alignment: u64,
    max_instances: u64,
    max_primitives: u64,
}
impl RayTracing {
    pub(super) fn new(
        instance: &ash::Instance,
        physical: vk::PhysicalDevice,
        device: &ash::Device,
    ) -> Self {
        let mut props = vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
        let mut chain = vk::PhysicalDeviceProperties2::default().push_next(&mut props);
        // SAFETY: extension support is checked when selecting this adapter.
        unsafe { instance.get_physical_device_properties2(physical, &mut chain) }
        Self {
            api: khr::acceleration_structure::Device::new(instance, device),
            scratch_alignment: u64::from(props.min_acceleration_structure_scratch_offset_alignment),
            max_instances: props.max_instance_count,
            max_primitives: props.max_primitive_count,
        }
    }
}

struct Structure {
    storage: Raw,
    handle: vk::AccelerationStructureKHR,
    address: Cell<Option<u64>>,
    pending: Cell<Option<compact::PendingCopy>>,
}
impl Drop for Structure {
    fn drop(&mut self) {
        let _ = self.finish_copy();
        if let Some(rt) = &self.storage.native.rt {
            // SAFETY: the sole remaining reference destroys the AS before
            // dropping its backing allocation. No build remains in flight.
            unsafe { rt.api.destroy_acceleration_structure(self.handle, None) }
        }
    }
}
#[derive(Clone)]
pub struct VulkanBlas(Rc<Structure>, Option<Rc<Topology>>);

struct Topology {
    vertices: usize,
    indices: Vec<u32>,
}
pub struct VulkanTlas {
    structure: Rc<Structure>,
    set: vk::DescriptorSet,
    _references: Vec<VulkanBlas>,
}
impl Drop for VulkanTlas {
    fn drop(&mut self) {
        let native = &self.structure.storage.native;
        // SAFETY: the set is idle and freed before its TLAS is destroyed.
        unsafe {
            let _ = native
                .device
                .free_descriptor_sets(native.descriptors, &[self.set]);
        }
    }
}

impl Raw {
    fn address(&self) -> u64 {
        // SAFETY: only called on address-enabled RT buffers, with allocation
        // flags enabled by the device's gpu-allocator configuration.
        unsafe {
            self.native.device.get_buffer_device_address(
                &vk::BufferDeviceAddressInfo::default().buffer(self.handle),
            )
        }
    }
}

impl Native {
    fn input(self: &Rc<Self>, size: usize, words: impl Iterator<Item = u32>) -> Result<Raw> {
        let usage = vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS
            | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
        let mut input = self.raw(size as u64, usage, MemoryLocation::CpuToGpu)?;
        input.write_words(words)?;
        Ok(input)
    }
    fn allocate_structure(
        self: &Rc<Self>,
        ty: vk::AccelerationStructureTypeKHR,
        size: u64,
    ) -> Result<Rc<Structure>> {
        let rt = self.rt.as_ref().ok_or(RhiError::UnsupportedRayTracing)?;
        let storage = self.raw(
            size,
            vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS
                | vk::BufferUsageFlags::ACCELERATION_STRUCTURE_STORAGE_KHR,
            MemoryLocation::GpuOnly,
        )?;
        let desc = vk::AccelerationStructureCreateInfoKHR::default()
            .ty(ty)
            .buffer(storage.handle)
            .size(size);
        // SAFETY: storage starts at offset zero and has the driver's reported size.
        let handle = unsafe { rt.api.create_acceleration_structure(&desc, None) }?;
        Ok(Rc::new(Structure {
            storage,
            handle,
            address: Cell::new(None),
            pending: Cell::new(None),
        }))
    }

    fn build(
        self: &Rc<Self>,
        ty: vk::AccelerationStructureTypeKHR,
        geometry: vk::AccelerationStructureGeometryKHR<'_>,
        count: u32,
        flags: BuildFlags,
        refit: Option<&Rc<Structure>>,
        deferred: Option<Vec<Raw>>,
    ) -> Result<Rc<Structure>> {
        let rt = self.rt.as_ref().ok_or(RhiError::UnsupportedRayTracing)?;
        let geometries = [geometry];
        let mut build = vk::AccelerationStructureBuildGeometryInfoKHR::default()
            .ty(ty)
            .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
            .flags(flags)
            .geometries(&geometries);
        let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
        // SAFETY: exactly one primitive count for the single live geometry.
        unsafe {
            rt.api.get_acceleration_structure_build_sizes(
                vk::AccelerationStructureBuildTypeKHR::DEVICE,
                &build,
                &[count],
                &mut sizes,
            )
        }
        let addressable = vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
        let (result, scratch_size) = if let Some(existing) = refit {
            build = build
                .mode(vk::BuildAccelerationStructureModeKHR::UPDATE)
                .src_acceleration_structure(existing.handle);
            (existing.clone(), sizes.update_scratch_size)
        } else {
            (
                self.allocate_structure(ty, sizes.acceleration_structure_size)?,
                sizes.build_scratch_size,
            )
        };
        let alignment = rt.scratch_alignment;
        let scratch_len = scratch_size
            .checked_add(alignment)
            .ok_or(RhiError::Invalid("scratch size overflow"))?;
        let scratch = self.raw(
            scratch_len,
            addressable | vk::BufferUsageFlags::STORAGE_BUFFER,
            MemoryLocation::GpuOnly,
        )?;
        let address = scratch
            .address()
            .checked_next_multiple_of(alignment)
            .ok_or(RhiError::Driver("invalid scratch alignment"))?;
        let query = flags
            .contains(BuildFlags::ALLOW_COMPACTION)
            .then(|| compact::SizeQuery::new(&self.device))
            .transpose()?;
        build = build
            .dst_acceleration_structure(result.handle)
            .scratch_data(vk::DeviceOrHostAddressKHR {
                device_address: address,
            });
        let range = [vk::AccelerationStructureBuildRangeInfoKHR::default().primitive_count(count)];
        let record = |_: &ash::Device, cmd| {
            // SAFETY: one matching range for one geometry. All input, scratch
            // and output allocations outlive this build via its timeline guard.
            unsafe {
                rt.api
                    .cmd_build_acceleration_structures(cmd, &[build], &[&range])
            }
            if let Some(query) = &query {
                self.barrier(cmd);
                query.record(rt, cmd, result.handle);
            }
        };
        if let Some(mut inputs) = deferred {
            inputs.push(scratch);
            self.enqueue_geometry(&result, inputs, record)?;
            return Ok(result);
        }
        self.execute(record)?;
        if let Some(query) = query {
            let size = query.size()?;
            if size < sizes.acceleration_structure_size {
                return self.compact(result, size);
            }
        }
        Ok(result)
    }
}

impl Structure {
    fn address(&self) -> Result<u64> {
        if let Some(address) = self.address.get() {
            return Ok(address);
        }
        self.finish_copy()?;
        let rt = self
            .storage
            .native
            .rt
            .as_ref()
            .ok_or(RhiError::UnsupportedRayTracing)?;
        let info = vk::AccelerationStructureDeviceAddressInfoKHR::default()
            .acceleration_structure(self.handle);
        // SAFETY: the completed structure is backed by addressable device memory.
        let address = unsafe { rt.api.get_acceleration_structure_device_address(&info) };
        if address == 0 {
            return Err(RhiError::Driver(
                "missing Vulkan acceleration structure address",
            ));
        }
        self.address.set(Some(address));
        Ok(address)
    }
}

impl VulkanDevice {
    fn triangles(
        &self,
        vertices: &[[f32; 3]],
        indices: &[u32],
        flags: BuildFlags,
        refit: Option<&Rc<Structure>>,
        queued: Option<bool>,
    ) -> Result<Rc<Structure>> {
        let rt = self.0.rt.as_ref().ok_or(RhiError::UnsupportedRayTracing)?;
        validate::blas(vertices, indices)?;
        let count = (indices.len() / 3) as u32;
        if u64::from(count) > rt.max_primitives {
            return Err(RhiError::Invalid("Vulkan primitive limit exceeded"));
        }
        // Route synchronous dynamic/static BLAS vertex+index inputs through the ReBAR
        // write-combine ring when active; keep async deferred builds on dedicated buffers.
        let mut packed = Vec::new();
        let ring_addresses = if queued.is_none() && self.0.rebar.borrow().is_some() {
            packed.reserve(vertices.len() * 3 + indices.len());
            packed.extend(vertices.iter().flatten().map(|v| v.to_bits()));
            let idx_offset = packed.len() as u64 * 4;
            packed.extend_from_slice(indices);
            self.0
                .rebar
                .borrow_mut()
                .as_mut()
                .and_then(|ring| ring.write_words(&packed, 16))
                .map(|slice| (slice.device_address, slice.device_address + idx_offset))
        } else {
            None
        };
        let (fallback_inputs, v_addr, i_addr) = if let Some((v_addr, i_addr)) = ring_addresses {
            (None, v_addr, i_addr)
        } else {
            let v = self.0.input(
                size_of_val(vertices),
                vertices.iter().flatten().map(|v| v.to_bits()),
            )?;
            let i = self
                .0
                .input(size_of_val(indices), indices.iter().copied())?;
            let addrs = (v.address(), i.address());
            (Some(vec![v, i]), addrs.0, addrs.1)
        };
        let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
            .vertex_format(vk::Format::R32G32B32_SFLOAT)
            .vertex_stride(12)
            .max_vertex(vertices.len() as u32 - 1)
            .vertex_data(vk::DeviceOrHostAddressConstKHR {
                device_address: v_addr,
            })
            .index_type(vk::IndexType::UINT32)
            .index_data(vk::DeviceOrHostAddressConstKHR {
                device_address: i_addr,
            });
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
            .flags(if queued == Some(false) {
                vk::GeometryFlagsKHR::empty()
            } else {
                vk::GeometryFlagsKHR::OPAQUE
            })
            .geometry(vk::AccelerationStructureGeometryDataKHR { triangles });
        let (keep_alive, deferred) = if queued.is_some() {
            (None, fallback_inputs)
        } else {
            (fallback_inputs, None)
        };
        let result = self.0.build(
            vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL,
            geometry,
            count,
            flags,
            refit,
            deferred,
        );
        // Keep `keep_alive` alive until after synchronous `build` completes.
        drop(keep_alive);
        drop(packed);
        result
    }
}

impl AccelerationDevice for VulkanDevice {
    type Blas = VulkanBlas;
    type Tlas = VulkanTlas;

    fn build_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        Ok(VulkanBlas(
            self.triangles(vertices, indices, BuildFlags::PREFER_FAST_TRACE, None, None)?,
            None,
        ))
    }

    fn poll_blas(&self, blas: &Self::Blas) -> Result<bool> {
        self.0.check(&blas.0.storage.native)?;
        blas.0.poll()
    }
    fn enqueue_blas(
        &self,
        vertices: &[[f32; 3]],
        indices: &[u32],
        opaque: bool,
    ) -> Result<Self::Blas> {
        Ok(VulkanBlas(
            self.triangles(
                vertices,
                indices,
                BuildFlags::PREFER_FAST_TRACE,
                None,
                Some(opaque),
            )?,
            None,
        ))
    }
    fn build_streamed_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        let flags = BuildFlags::PREFER_FAST_TRACE | BuildFlags::ALLOW_COMPACTION;
        Ok(VulkanBlas(
            self.triangles(vertices, indices, flags, None, None)?,
            None,
        ))
    }

    fn build_dynamic_blas(&self, vertices: &[[f32; 3]], indices: &[u32]) -> Result<Self::Blas> {
        let flags = BuildFlags::PREFER_FAST_BUILD | BuildFlags::ALLOW_UPDATE;
        let structure = self.triangles(vertices, indices, flags, None, None)?;
        Ok(VulkanBlas(
            structure,
            Some(Rc::new(Topology {
                vertices: vertices.len(),
                indices: indices.to_vec(),
            })),
        ))
    }

    fn update_blas(
        &self,
        blas: &mut Self::Blas,
        vertices: &[[f32; 3]],
        indices: &[u32],
    ) -> Result<()> {
        self.0.check(&blas.0.storage.native)?;
        let topology = blas
            .1
            .as_ref()
            .ok_or(RhiError::Invalid("cannot refit static BLAS"))?;
        if topology.vertices != vertices.len() || topology.indices != indices {
            return Err(RhiError::Invalid("BLAS refit requires identical topology"));
        }
        // Retained TLAS snapshots must continue seeing their original geometry.
        let existing = (Rc::strong_count(&blas.0) == 1).then_some(&blas.0);
        let flags = BuildFlags::PREFER_FAST_BUILD | BuildFlags::ALLOW_UPDATE;
        blas.0 = self.triangles(vertices, indices, flags, existing, None)?;
        Ok(())
    }

    fn prepare_rays(&self) -> Result<()> {
        if self.1.get().is_none() {
            let code = crate::shader::ray_spirv()?;
            let pipeline = self
                .0
                .spirv_pipeline(&code, c"trace_main", self.0.ray_layout)?;
            let _ = self.1.set(pipeline);
        }
        Ok(())
    }

    fn trace_rays(
        &self,
        tlas: &Self::Tlas,
        storage: &Self::Buffer,
        groups: [u32; 3],
    ) -> Result<()> {
        use crate::{Buffer, BufferKind};
        if storage.kind() != BufferKind::Storage || storage.size_bytes() < 16 || groups[2] != 1 {
            return Err(RhiError::Invalid("invalid ray dispatch"));
        }
        self.0.check(&tlas.structure.storage.native)?;
        self.prepare_rays()?;
        let pipeline = self
            .1
            .get()
            .ok_or(RhiError::Driver("missing ray pipeline"))?;
        self.dispatch_rays(tlas, pipeline, storage, groups)
    }

    fn build_tlas(&self, instances: &[Instance<'_, Self::Blas>]) -> Result<Self::Tlas> {
        let rt = self.0.rt.as_ref().ok_or(RhiError::UnsupportedRayTracing)?;
        validate::tlas(instances)?;
        if instances.len() as u64 > rt.max_instances {
            return Err(RhiError::Invalid("Vulkan instance limit exceeded"));
        }
        let mut references = Vec::with_capacity(instances.len());
        let mut addresses = Vec::with_capacity(instances.len());
        for item in instances {
            self.0.check(&item.blas.0.storage.native)?;
            addresses.push(item.blas.0.address()?);
            references.push(item.blas.clone());
        }
        // VkAccelerationStructureInstanceKHR is 12 row-major floats, ID/mask,
        // SBT offset/flags and the 64-bit AS device address, tightly packed.
        let words = instances.iter().zip(addresses).flat_map(|(item, address)| {
            item.transform
                .into_iter()
                .flatten()
                .map(f32::to_bits)
                .chain([
                    item.id | (u32::from(item.mask) << 24),
                    0,
                    address as u32,
                    (address >> 32) as u32,
                ])
        });
        let size = instances
            .len()
            .checked_mul(64)
            .ok_or(RhiError::Invalid("instance data overflow"))?;
        let input = self.0.input(size, words)?;
        let address = input.address();
        if !address.is_multiple_of(16) {
            return Err(RhiError::Driver("unaligned Vulkan instance address"));
        }
        let data = vk::AccelerationStructureGeometryInstancesDataKHR::default().data(
            vk::DeviceOrHostAddressConstKHR {
                device_address: address,
            },
        );
        let geometry = vk::AccelerationStructureGeometryKHR::default()
            .geometry_type(vk::GeometryTypeKHR::INSTANCES)
            .geometry(vk::AccelerationStructureGeometryDataKHR { instances: data });
        let structure = self.0.build(
            vk::AccelerationStructureTypeKHR::TOP_LEVEL,
            geometry,
            instances.len() as u32,
            BuildFlags::PREFER_FAST_TRACE,
            None,
            None,
        )?;
        let set = self.0.allocate_set(self.0.scene)?;
        let handles = [structure.handle];
        let mut scene = vk::WriteDescriptorSetAccelerationStructureKHR::default()
            .acceleration_structures(&handles);
        let writes = [vk::WriteDescriptorSet::default()
            .dst_set(set)
            .descriptor_type(vk::DescriptorType::ACCELERATION_STRUCTURE_KHR)
            .descriptor_count(1)
            .push_next(&mut scene)];
        // SAFETY: newly allocated set references one completed, retained TLAS.
        unsafe { self.0.device.update_descriptor_sets(&writes, &[]) }
        Ok(VulkanTlas {
            structure,
            set,
            _references: references,
        })
    }
}

impl VulkanDevice {
    #[cfg(test)]
    pub(crate) fn probe(&self, tlas: &VulkanTlas, shader: &[u32]) -> Result<Vec<u32>> {
        use crate::{BufferKind, Device, Queue};
        self.0.check(&tlas.structure.storage.native)?;
        let output = self.create_buffer(BufferKind::Storage, &[0; 4])?;
        let pipeline = self.0.spirv_pipeline(shader, c"probe", self.0.ray_layout)?;
        self.dispatch_rays(tlas, &pipeline, &output, [1; 3])?;
        self.queue().read_buffer(&output)
    }

    fn dispatch_rays(
        &self,
        tlas: &VulkanTlas,
        pipeline: &super::VulkanPipeline,
        output: &super::VulkanBuffer,
        groups: [u32; 3],
    ) -> Result<()> {
        self.0.check(&tlas.structure.storage.native)?;
        self.0.check(&output.0.raw.native)?;
        validate::dispatch(pipeline, output, groups)?;
        self.0.execute(|device, cmd| {
            // SAFETY: verified ray shader consumes one raw UAV and the
            // retained TLAS. Both sets are live through queue completion.
            unsafe {
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline.0.handle);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::COMPUTE,
                    self.0.ray_layout,
                    0,
                    &[output.0.set, tlas.set],
                    &[],
                );
                device.cmd_dispatch(cmd, groups[0], groups[1], groups[2]);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AdapterPreference, BufferKind, Device, Queue, RayTracingTier};

    #[test]
    fn compact_route_and_refit_door_preserve_tlas_snapshots() -> Result<()> {
        let device = match VulkanDevice::new_with_validation(AdapterPreference::Auto) {
            Err(RhiError::Unavailable(_)) => return Ok(()),
            result => result?,
        };
        if device.capabilities().ray_tracing != RayTracingTier::InlineRayQuery {
            return Ok(());
        }
        let triangle = |x: f32, z: f32| [[x - 1., -1., z], [x + 1., -1., z], [x, 1., z]];
        let vertices: Vec<_> = (0..1024)
            .flat_map(|n| triangle(3. * n as f32, 7.))
            .collect();
        let indices: Vec<_> = (0..vertices.len() as u32).collect();
        // A cancelled stream must keep the pending copy alive until completion.
        drop(device.build_streamed_blas(&vertices, &indices)?);
        let mut block = device.build_streamed_blas(&vertices, &indices)?;
        assert!(device.update_blas(&mut block, &vertices, &indices).is_err());
        let mut door = device.build_dynamic_blas(&triangle(0., 2.), &[0, 1, 2])?;
        assert!(
            device
                .update_blas(&mut door, &triangle(0., 3.), &[2, 1, 0])
                .is_err()
        );
        let scene = |door: &VulkanBlas| {
            device.build_tlas(&[(&block, 42), (door, 43)].map(|(blas, id)| Instance {
                blas,
                id,
                mask: 255,
                transform: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
            }))
        };
        let trace = |tlas: &VulkanTlas| -> Result<[u32; 2]> {
            let mut words = [0u32; 24];
            words[1] = 1;
            words[2] = 1;
            words[14] = 1;
            words[15] = 16;
            words[22] = 1f32.to_bits();
            words[23] = 10f32.to_bits();
            let buffer = device.create_buffer(BufferKind::Storage, &words)?;
            device.trace_rays(tlas, &buffer, [1; 3])?;
            let result = device.queue().read_buffer(&buffer)?;
            Ok([result[16], result[17]])
        };
        let old = scene(&door)?;
        let before = door.0.handle;
        device.update_blas(&mut door, &triangle(3., 2.), &[0, 1, 2])?;
        assert_ne!(door.0.handle, before);
        assert_eq!(trace(&old)?, [43, 2f32.to_bits()]);
        assert_eq!(trace(&scene(&door)?)?, [42, 7f32.to_bits()]);
        let unique = door.0.handle;
        device.update_blas(&mut door, &triangle(0., 4.), &[0, 1, 2])?;
        assert_eq!(door.0.handle, unique);
        assert_eq!(trace(&scene(&door)?)?, [43, 4f32.to_bits()]);
        Ok(())
    }
}
