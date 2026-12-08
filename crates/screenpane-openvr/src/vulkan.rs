// SPDX-License-Identifier: AGPL-3.0-or-later
//! A Vulkan instance and device that SteamVR accepts: the instance and device extensions come from the
//! compositor, and the physical device is the one `IVRSystem::GetOutputDevice` names.
//!
//! What SteamVR needs from the image given to `SetOverlayTexture` (`TextureType_Vulkan`):
//! - `openvr.h` (SDK 2.15.6) says only: the handle is a pointer to `VRVulkanTextureData_t` (image, device, physical
//!   device, instance, queue, queue family, size, format, sample count); the instance must have the compositor's
//!   extensions; call `VR_ShutdownInternal` before the Vulkan objects are destroyed. It does not name a layout or
//!   usage flags.
//! - Valve's sample (`samples/hellovr_vulkan/hellovr_vulkan_main.cpp`, line 3139) says the image must be in
//!   `VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL` when it is submitted ("which requires this layout for submit"). Its
//!   usage is `COLOR_ATTACHMENT | SAMPLED | TRANSFER_SRC`; `OVERLAY_USAGE` below adds `TRANSFER_DST` so we can
//!   upload to it. `LayoutMover` moves an image between `COLOR_ATTACHMENT_OPTIMAL` (where our converter and
//!   renderer leave it) and `TRANSFER_SRC_OPTIMAL`.
//! - Whether the runtime copies the texture on `SetOverlayTexture` is not stated in the header: measure it.

use std::ffi::CStr;

use anyhow::{Context, Result, bail};
use ash::vk::{self, Handle};
use screenpane_render::VkContext;
use tracing::{debug, info};

use crate::runtime::Runtime;

/// Usage flags for an overlay image (see the module doc).
pub const OVERLAY_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw());

/// Owns the device; destroys it on drop (drop every user and shut OpenVR down first).
pub struct VulkanDevice {
    pub vk: VkContext,
    /// Never dropped: the instance is never destroyed (same reason as `Headless` in screenpane-render).
    _entry: std::mem::ManuallyDrop<ash::Entry>,
    pub device_name: String,
    /// The device's `maxImageDimension2D`.
    pub max_image_dimension: u32,
}

/// Makes the instance and device. `rt` must be started.
pub fn make_vulkan(rt: &Runtime) -> Result<VulkanDevice> {
    unsafe {
        let entry = ash::Entry::load().context("loading libvulkan")?;
        let inst_exts = rt.vulkan_instance_extensions()?;
        info!("compositor instance extensions: {inst_exts:?}");
        let ext_ptrs: Vec<_> = inst_exts.iter().map(|c| c.as_ptr()).collect();
        let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
        let instance = entry
            .create_instance(&vk::InstanceCreateInfo::default().application_info(&app)
                .enabled_extension_names(&ext_ptrs), None)
            .context("creating the Vulkan instance")?;
        match make_device(rt, &instance) {
            Ok((physical_device, queue_family_index, device, device_name)) => {
                let queue = device.get_device_queue(queue_family_index, 0);
                let max_image_dimension = instance.get_physical_device_properties(physical_device).limits
                    .max_image_dimension2_d;
                Ok(VulkanDevice {
                    vk: VkContext { instance, physical_device, device, queue, queue_family_index },
                    _entry: std::mem::ManuallyDrop::new(entry),
                    device_name,
                    max_image_dimension,
                })
            }
            Err(e) => {
                instance.destroy_instance(None);
                Err(e)
            }
        }
    }
}

unsafe fn make_device(rt: &Runtime, instance: &ash::Instance) -> Result<(vk::PhysicalDevice, u32, ash::Device, String)> {
    unsafe {
        let all = instance.enumerate_physical_devices()?;
        let wanted = rt.output_device(instance.handle().as_raw())?;
        let pd = if wanted != 0 {
            let pd = vk::PhysicalDevice::from_raw(wanted);
            if !all.contains(&pd) {
                bail!("SteamVR wants a Vulkan device that this instance does not list");
            }
            pd
        } else {
            debug!("GetOutputDevice returned 0: using the first device");
            *all.first().context("no Vulkan device")?
        };
        let props = instance.get_physical_device_properties(pd);
        let name = props.device_name_as_c_str().map(CStr::to_string_lossy).unwrap_or_default().into_owned();
        let family = instance.get_physical_device_queue_family_properties(pd).iter()
            .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE))
            .context("the Vulkan device has no queue with graphics and compute")? as u32;
        let dev_exts = rt.vulkan_device_extensions(pd.as_raw())?;
        info!("Vulkan device {name}, queue family {family}, compositor device extensions: {dev_exts:?}");
        let ext_ptrs: Vec<_> = dev_exts.iter().map(|c| c.as_ptr()).collect();
        let device = instance.create_device(pd, &vk::DeviceCreateInfo::default().queue_create_infos(
            &[vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.0])])
            .enabled_extension_names(&ext_ptrs), None).context("creating the Vulkan device")?;
        Ok((pd, family, device, name))
    }
}

/// An image for an overlay (RGBA8 UNORM, `OVERLAY_USAGE`, device-local); freed on drop.
pub struct OverlayImage {
    device: ash::Device,
    pub image: vk::Image,
    memory: vk::DeviceMemory,
    pub width: u32,
    pub height: u32,
}

impl OverlayImage {
    pub const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

    pub fn new(vk: &VkContext, width: u32, height: u32) -> Result<Self> {
        let d = &vk.device;
        unsafe {
            let image = d.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D)
                .format(Self::FORMAT).extent(vk::Extent3D { width, height, depth: 1 }).mip_levels(1).array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1).tiling(vk::ImageTiling::OPTIMAL).usage(OVERLAY_USAGE)
                .sharing_mode(vk::SharingMode::EXCLUSIVE).initial_layout(vk::ImageLayout::UNDEFINED), None)
                .context("creating the overlay image")?;
            let req = d.get_image_memory_requirements(image);
            let props = vk.instance.get_physical_device_memory_properties(vk.physical_device);
            let Some(ty) = (0..props.memory_type_count).find(|&i| req.memory_type_bits & (1 << i) != 0
                && props.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
            else {
                d.destroy_image(image, None);
                bail!("no device-local Vulkan memory for the overlay image");
            };
            let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
                .memory_type_index(ty), None).context("allocating the overlay image")?;
            d.bind_image_memory(image, memory, 0)?;
            Ok(Self { device: d.clone(), image, memory, width, height })
        }
    }
}

/// Moves images between layouts on the queue and waits for it (a small one-time cost per call). Contents are kept.
pub struct LayoutMover {
    device: ash::Device,
    queue: vk::Queue,
    pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
}

impl LayoutMover {
    pub fn new(vk: &VkContext) -> Result<Self> {
        let d = &vk.device;
        unsafe {
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default()
                .queue_family_index(vk.queue_family_index).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None)?;
            let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool)
                .command_buffer_count(1))?[0];
            let fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
            Ok(Self { device: d.clone(), queue: vk.queue, pool, cmd, fence })
        }
    }

    /// Moves `image` from `old` to `new` (contents kept) and waits until the GPU has done it, and all work that
    /// was submitted to the queue before. The layouts of an overlay image are `COLOR_ATTACHMENT_OPTIMAL` and
    /// `TRANSFER_SRC_OPTIMAL`, but any two work.
    pub fn move_image(&self, image: vk::Image, old: vk::ImageLayout, new: vk::ImageLayout) -> Result<()> {
        let d = &self.device;
        let barrier = vk::ImageMemoryBarrier::default().image(image).old_layout(old).new_layout(new)
            .src_access_mask(vk::AccessFlags::MEMORY_WRITE)
            .dst_access_mask(vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
        unsafe {
            d.reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())?;
            d.begin_command_buffer(self.cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::ALL_COMMANDS,
                vk::DependencyFlags::empty(), &[], &[], &[barrier]);
            d.end_command_buffer(self.cmd)?;
            d.reset_fences(&[self.fence])?;
            d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&[self.cmd])], self.fence)?;
            d.wait_for_fences(&[self.fence], true, u64::MAX)?;
        }
        Ok(())
    }
}

impl Drop for LayoutMover {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.pool, None);
        }
    }
}

impl Drop for OverlayImage {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

impl Drop for VulkanDevice {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vk.device.device_wait_idle();
            self.vk.device.destroy_device(None);
        }
    }
}
