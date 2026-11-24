// SPDX-License-Identifier: AGPL-3.0-or-later
//! A Vulkan instance and device made without OpenXR, for tests and tools: the real GPU on the Frame, or a
//! software device (Mesa lavapipe) in the build container. In the app, OpenXR makes the device instead.

use anyhow::{Context, Result};
use ash::vk;

use crate::VkContext;

/// Owns the device and destroys it on drop (drop every user first). The instance stays loaded (see `Drop`).
pub struct Headless {
    pub vk: VkContext,
    /// Never dropped, because the instance is never destroyed (see `Drop`).
    _entry: std::mem::ManuallyDrop<ash::Entry>,
    pub device_name: String,
}

impl Headless {
    /// The first device with a graphics + compute queue; a hardware device wins over a CPU one.
    pub fn new() -> Result<Self> {
        unsafe {
            let entry = ash::Entry::load().context("loading libvulkan")?;
            let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
            let instance = entry
                .create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None)
                .context("creating a Vulkan instance")?;
            let mut best: Option<(vk::PhysicalDevice, u32, bool, String)> = None;
            for pd in instance.enumerate_physical_devices()? {
                let props = instance.get_physical_device_properties(pd);
                let Some(q) = instance.get_physical_device_queue_family_properties(pd).iter()
                    .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE))
                else {
                    continue;
                };
                let hw = props.device_type != vk::PhysicalDeviceType::CPU;
                let name = props.device_name_as_c_str().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
                if best.as_ref().is_none_or(|b| hw && !b.2) {
                    best = Some((pd, q as u32, hw, name));
                }
            }
            let Some((physical_device, queue_family_index, _, device_name)) = best else {
                instance.destroy_instance(None);
                anyhow::bail!("no Vulkan device with graphics and compute");
            };
            let device = instance.create_device(physical_device, &vk::DeviceCreateInfo::default().queue_create_infos(
                &[vk::DeviceQueueCreateInfo::default().queue_family_index(queue_family_index)
                    .queue_priorities(&[1.0])]), None).context("creating the Vulkan device")?;
            let queue = device.get_device_queue(queue_family_index, 0);
            Ok(Self {
                vk: VkContext { instance, physical_device, device, queue, queue_family_index },
                _entry: std::mem::ManuallyDrop::new(entry),
                device_name,
            })
        }
    }

    /// An RGBA8 image usable as a `Converter::submit` target (TRANSFER_DST), like a swapchain image.
    pub fn target(&self, width: u32, height: u32) -> Result<TargetImage> {
        let image = unsafe {
            crate::make_image(&self.vk, width, height, vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::COLOR_ATTACHMENT)?
        };
        Ok(TargetImage { vk: self.vk.clone(), image })
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vk.device.device_wait_idle();
            self.vk.device.destroy_device(None);
            // The instance is not destroyed (a small leak; tests and tools only). Destroying the last instance
            // lets the Vulkan loader unload the driver. With Mesa Turnip (the Frame's Adreno 750) a thread that
            // used Vulkan then crashes when it exits: SIGSEGV in `__nptl_deallocate_tsd`, a thread-local
            // destructor that points into the unloaded driver (found 2026-11-23 with `tests/pipeline.rs`;
            // lavapipe does not crash).
        }
    }
}

/// A target image; freed on drop.
pub struct TargetImage {
    vk: VkContext,
    image: crate::Image,
}

impl TargetImage {
    pub fn image(&self) -> vk::Image {
        self.image.image
    }

    /// Copies the image (RGBA8, in COLOR_ATTACHMENT_OPTIMAL) back to the CPU, row by row. Waits for the GPU.
    pub fn read(&self, width: u32, height: u32) -> Result<Vec<u8>> {
        let d = &self.vk.device;
        let size = width as u64 * height as u64 * 4;
        unsafe {
            d.device_wait_idle()?;
            let buf = d.create_buffer(&vk::BufferCreateInfo::default().size(size)
                .usage(vk::BufferUsageFlags::TRANSFER_DST).sharing_mode(vk::SharingMode::EXCLUSIVE), None)?;
            let req = d.get_buffer_memory_requirements(buf);
            let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
                .memory_type_index(self.vk.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE
                    | vk::MemoryPropertyFlags::HOST_COHERENT)?), None)?;
            d.bind_buffer_memory(buf, mem, 0)?;
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default()
                .queue_family_index(self.vk.queue_family_index), None)?;
            let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool)
                .command_buffer_count(1))?[0];
            d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0,
                level_count: 1, base_array_layer: 0, layer_count: 1 };
            d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(), &[], &[], &[vk::ImageMemoryBarrier::default().image(self.image.image)
                    .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .subresource_range(range)]);
            d.cmd_copy_image_to_buffer(cmd, self.image.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buf,
                &[vk::BufferImageCopy {
                    buffer_offset: 0, buffer_row_length: 0, buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0, base_array_layer: 0, layer_count: 1 },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D { width, height, depth: 1 },
                }]);
            d.end_command_buffer(cmd)?;
            let fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
            d.queue_submit(self.vk.queue, &[vk::SubmitInfo::default().command_buffers(&[cmd])], fence)?;
            d.wait_for_fences(&[fence], true, u64::MAX)?;
            let ptr = d.map_memory(mem, 0, size, vk::MemoryMapFlags::empty())? as *const u8;
            let out = std::slice::from_raw_parts(ptr, size as usize).to_vec();
            d.unmap_memory(mem);
            d.destroy_fence(fence, None);
            d.destroy_command_pool(pool, None);
            d.destroy_buffer(buf, None);
            d.free_memory(mem, None);
            Ok(out)
        }
    }
}

impl Drop for TargetImage {
    fn drop(&mut self) {
        let d = &self.vk.device;
        unsafe {
            let _ = d.device_wait_idle();
            d.destroy_image_view(self.image.view, None);
            d.destroy_image(self.image.image, None);
            d.free_memory(self.image.memory, None);
        }
    }
}
