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
