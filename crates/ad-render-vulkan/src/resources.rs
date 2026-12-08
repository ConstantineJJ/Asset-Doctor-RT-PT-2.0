use crate::{context::GpuResult, gpu::Gpu};
use ash::vk;
use std::sync::Arc;

pub(crate) fn memory_type(gpu: &Gpu, bits: u32, flags: vk::MemoryPropertyFlags) -> GpuResult<u32> {
    // SAFETY: Read-only physical-device query on a live instance.
    let memory = unsafe {
        gpu.surface
            .context
            .instance
            .get_physical_device_memory_properties(gpu.physical)
    };
    (0..memory.memory_type_count)
        .find(|&i| {
            bits & (1 << i) != 0
                && memory.memory_types[i as usize]
                    .property_flags
                    .contains(flags)
        })
        .ok_or_else(|| "No compatible GPU memory type".into())
}

/// R1 (review of v2.16.1): the memory types a buffer may take, best first:
/// host-visible coherent types that are also device-local, then the other
/// host-visible coherent ones. Each allowed type appears once.
pub(crate) fn buffer_memory_candidates(types: &[vk::MemoryPropertyFlags], bits: u32) -> Vec<u32> {
    let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let (fast, slow): (Vec<u32>, Vec<u32>) = (0..types.len().min(32) as u32)
        .filter(|&i| bits & (1 << i) != 0 && types[i as usize].contains(host))
        .partition(|&i| types[i as usize].contains(vk::MemoryPropertyFlags::DEVICE_LOCAL));
    fast.into_iter().chain(slow).collect()
}

/// Whether a failed allocation may still succeed with another memory type
/// (out of memory); any other Vulkan error stops the upload.
fn recoverable(error: vk::Result) -> bool {
    matches!(
        error,
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY
    )
}

/// Tries each candidate type once, in order: the first allocation that
/// succeeds wins (with its type and the number of types tried); out of
/// memory moves on to the next type, any other error is returned at once.
pub(crate) fn allocate_first<T>(
    candidates: &[u32],
    mut allocate: impl FnMut(u32) -> Result<T, vk::Result>,
) -> GpuResult<(T, u32, usize)> {
    let mut last = None;
    for (tried, &index) in candidates.iter().enumerate() {
        match allocate(index) {
            Ok(value) => return Ok((value, index, tried + 1)),
            Err(error) if recoverable(error) => last = Some(error),
            Err(error) => return Err(error.into()),
        }
    }
    Err(match last {
        None => "No compatible GPU memory type".into(),
        Some(error) => format!(
            "GPU buffer memory: all {} compatible types failed ({error})",
            candidates.len()
        )
        .into(),
    })
}

/// Buffer bytes held now in device-local and in system memory (measurement).
static BUFFER_BYTES_DEVICE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static BUFFER_BYTES_HOST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The memory type the last buffer took: a change is logged (smoke evidence).
static BUFFER_LAST_TYPE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Buffer bytes held now: (device-local, system memory).
pub fn buffer_memory_bytes() -> (u64, u64) {
    use std::sync::atomic::Ordering::Relaxed;
    (
        BUFFER_BYTES_DEVICE.load(Relaxed),
        BUFFER_BYTES_HOST.load(Relaxed),
    )
}
fn counter(device_local: bool) -> &'static std::sync::atomic::AtomicU64 {
    if device_local {
        &BUFFER_BYTES_DEVICE
    } else {
        &BUFFER_BYTES_HOST
    }
}

pub(crate) struct Buffer {
    pub handle: vk::Buffer,
    memory: vk::DeviceMemory,
    gpu: Arc<Gpu>,
    size: usize,
    /// Bytes allocated and whether in device-local memory (counters).
    allocated: Option<(u64, bool)>,
}
fn validate_write(size: usize, length: usize) -> GpuResult<()> {
    if length == 0 || size != length {
        return Err("GPU buffer overwrite must match its nonzero allocation size".into());
    }
    Ok(())
}
impl Buffer {
    pub fn size(&self) -> usize {
        self.size
    }
    pub fn upload(gpu: Arc<Gpu>, bytes: &[u8], usage: vk::BufferUsageFlags) -> GpuResult<Self> {
        if bytes.is_empty() {
            return Err("Cannot upload an empty GPU buffer".into());
        }
        let mut buffer = Self {
            handle: vk::Buffer::null(),
            memory: vk::DeviceMemory::null(),
            gpu,
            size: bytes.len(),
            allocated: None,
        };
        // SAFETY: Self owns each allocation before the next fallible operation.
        // Mapped coherent memory has at least bytes.len initialized input bytes.
        unsafe {
            buffer.handle = buffer.gpu.device.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(bytes.len() as u64)
                    .usage(usage)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )?;
            let req = buffer
                .gpu
                .device
                .get_buffer_memory_requirements(buffer.handle);
            // ADR-0068 step 8: vertex, index and skinning buffers live in
            // video memory the CPU can still write (resizable BAR or the
            // small BAR window); only when there is none, or it is full,
            // in system memory that the GPU reads over the bus (the old
            // behaviour, measured 3x slower with ten Compare models).
            // R1: every compatible type is tried once, best first.
            let memory = buffer
                .gpu
                .surface
                .context
                .instance
                .get_physical_device_memory_properties(buffer.gpu.physical);
            let types: Vec<vk::MemoryPropertyFlags> = memory.memory_types
                [..memory.memory_type_count as usize]
                .iter()
                .map(|t| t.property_flags)
                .collect();
            let candidates = buffer_memory_candidates(&types, req.memory_type_bits);
            let (allocation, index, tried) = allocate_first(&candidates, |index| {
                buffer.gpu.device.allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(req.size)
                        .memory_type_index(index),
                    None,
                )
            })?;
            buffer.memory = allocation;
            let device_local =
                types[index as usize].contains(vk::MemoryPropertyFlags::DEVICE_LOCAL);
            counter(device_local).fetch_add(req.size, std::sync::atomic::Ordering::Relaxed);
            buffer.allocated = Some((req.size, device_local));
            if BUFFER_LAST_TYPE.swap(index, std::sync::atomic::Ordering::Relaxed) != index {
                eprintln!(
                    "gpu_buffer_memory device_local={device_local} type={index} heap={} tried={tried} candidates={}",
                    memory.memory_types[index as usize].heap_index,
                    candidates.len()
                );
            }
            buffer
                .gpu
                .device
                .bind_buffer_memory(buffer.handle, buffer.memory, 0)?;
            buffer.overwrite(bytes)?;
        }
        Ok(buffer)
    }
    /// # Safety
    /// Caller must retire every GPU access before overwriting this coherent buffer.
    pub unsafe fn overwrite(&self, bytes: &[u8]) -> GpuResult<()> {
        validate_write(self.size, bytes.len())?;
        // SAFETY: Allocation is HOST_VISIBLE|COHERENT (maybe also
        // DEVICE_LOCAL), bounds checked above;
        // caller guarantees no device access while mapped/copied.
        unsafe {
            let target = self.gpu.device.map_memory(
                self.memory,
                0,
                self.size as u64,
                vk::MemoryMapFlags::empty(),
            )?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            self.gpu.device.unmap_memory(self.memory);
        }
        Ok(())
    }
}

impl Buffer {
    /// Copies the buffer's bytes out.
    ///
    /// # Safety
    /// Caller must retire every GPU write to this coherent buffer first.
    pub unsafe fn read(&self) -> GpuResult<Vec<u8>> {
        let mut out = vec![0u8; self.size];
        // SAFETY: HOST_VISIBLE|COHERENT allocation of `size` bytes; caller
        // guarantees no device access while mapped.
        unsafe {
            let source = self.gpu.device.map_memory(
                self.memory,
                0,
                self.size as u64,
                vk::MemoryMapFlags::empty(),
            )?;
            std::ptr::copy_nonoverlapping(source.cast::<u8>(), out.as_mut_ptr(), self.size);
            self.gpu.device.unmap_memory(self.memory);
        }
        Ok(out)
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: Renderer retires submissions before releasing scene buffers;
        // failed candidates were never submitted. Buffer precedes its memory.
        unsafe {
            self.gpu.device.destroy_buffer(self.handle, None);
            self.gpu.device.free_memory(self.memory, None);
        }
        if let Some((bytes, device_local)) = self.allocated {
            counter(device_local).fetch_sub(bytes, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(crate) struct DepthTarget {
    pub view: vk::ImageView,
    image: vk::Image,
    memory: vk::DeviceMemory,
    gpu: Arc<Gpu>,
}
impl DepthTarget {
    pub fn new(gpu: Arc<Gpu>, extent: vk::Extent2D) -> GpuResult<Self> {
        let mut target = Self {
            view: vk::ImageView::null(),
            image: vk::Image::null(),
            memory: vk::DeviceMemory::null(),
            gpu,
        };
        // SAFETY: Live device, valid nonzero swapchain extent; owner cleans every
        // successful allocation on later failure. D32 feature checked explicitly.
        unsafe {
            let props = target
                .gpu
                .surface
                .context
                .instance
                .get_physical_device_format_properties(target.gpu.physical, vk::Format::D32_SFLOAT);
            if !props
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT)
            {
                return Err("GPU does not support D32 depth attachment".into());
            }
            target.image = target.gpu.device.create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(vk::Format::D32_SFLOAT)
                    .extent(vk::Extent3D {
                        width: extent.width,
                        height: extent.height,
                        depth: 1,
                    })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::OPTIMAL)
                    .usage(vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )?;
            let req = target
                .gpu
                .device
                .get_image_memory_requirements(target.image);
            let index = memory_type(
                &target.gpu,
                req.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )?;
            target.memory = target.gpu.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(index),
                None,
            )?;
            target
                .gpu
                .device
                .bind_image_memory(target.image, target.memory, 0)?;
            target.view = target.gpu.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(target.image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(vk::Format::D32_SFLOAT)
                    .subresource_range(
                        vk::ImageSubresourceRange::default()
                            .aspect_mask(vk::ImageAspectFlags::DEPTH)
                            .level_count(1)
                            .layer_count(1),
                    ),
                None,
            )?;
        }
        Ok(target)
    }
}
impl Drop for DepthTarget {
    fn drop(&mut self) {
        // SAFETY: Framebuffers/queued draws are retired by Swapchain owner first.
        unsafe {
            self.gpu.device.destroy_image_view(self.view, None);
            self.gpu.device.destroy_image(self.image, None);
            self.gpu.device.free_memory(self.memory, None);
        }
    }
}

#[cfg(test)]
mod buffer_tests {
    use super::*;
    #[test]
    fn coherent_overwrite_refuses_partial_empty_or_overlong_input_before_mapping() {
        assert!(validate_write(96, 96).is_ok());
        for size in [0, 95, 97] {
            assert!(validate_write(96, size).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::MemoryPropertyFlags as F;

    const HOST: F = F::from_raw(F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw());
    const FAST: F = F::from_raw(HOST.as_raw() | F::DEVICE_LOCAL.as_raw());

    #[test]
    fn candidates_put_device_local_first_and_list_each_type_once() {
        assert_eq!(buffer_memory_candidates(&[FAST, HOST], 0b11), [0, 1]);
        assert_eq!(buffer_memory_candidates(&[HOST, FAST], 0b11), [1, 0]);
        // Not allowed by the buffer, or not host-visible coherent: skipped.
        assert_eq!(
            buffer_memory_candidates(&[FAST, F::DEVICE_LOCAL, HOST], 0b110),
            [2]
        );
        assert!(buffer_memory_candidates(&[F::DEVICE_LOCAL], 0b1).is_empty());
    }

    #[test]
    fn a_failed_type_is_not_tried_again() {
        let mut calls = Vec::new();
        let result = allocate_first(&[0, 1], |i| {
            calls.push(i);
            if i == 0 {
                Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)
            } else {
                Ok("memory")
            }
        });
        assert_eq!(result.unwrap(), ("memory", 1, 2));
        assert_eq!(calls, [0, 1]);
    }

    #[test]
    fn every_type_failing_or_none_is_an_error() {
        let mut calls = Vec::new();
        let result: GpuResult<((), u32, usize)> = allocate_first(&[0, 1], |i| {
            calls.push(i);
            Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY)
        });
        assert!(result.is_err());
        assert_eq!(calls, [0, 1]);
        assert!(allocate_first(&[], |_| Ok(())).is_err());
    }

    #[test]
    fn a_terminal_error_stops_at_once() {
        let mut calls = Vec::new();
        let result: GpuResult<((), u32, usize)> = allocate_first(&[0, 1], |i| {
            calls.push(i);
            Err(vk::Result::ERROR_DEVICE_LOST)
        });
        let error = result.unwrap_err();
        assert_eq!(
            error.downcast_ref::<vk::Result>(),
            Some(&vk::Result::ERROR_DEVICE_LOST)
        );
        assert_eq!(calls, [0]);
    }
}
