// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-xr: the OpenXR side. Creates the OpenXR instance (SteamVR on the Frame), the Vulkan instance and
//! device through `XR_KHR_vulkan_enable2` (the runtime chooses them), the session, and one quad layer: a flat
//! screen in front of the user.
//!
//! The quad keeps showing the last released swapchain image, so a new image is drawn only when the Mac sent a
//! new picture (OpenXR allows a layer to reuse the last released image).

use anyhow::{Context, Result, bail};
use ash::vk::{self, Handle};
use openxr as xr;
use screenpane_render::VkContext;
use tracing::{debug, info, warn};

const VIEW_TYPE: xr::ViewConfigurationType = xr::ViewConfigurationType::PRIMARY_STEREO;
/// Vulkan 1.1 is enough for the converter (compute, image copies).
const VK_VERSION: u32 = vk::make_api_version(0, 1, 1, 0);

/// What the main loop should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Session not running (not yet ready, or paused by the runtime): poll again soon.
    Idle,
    /// Call `frame` now.
    Running,
    /// The runtime ended the session or we asked to exit.
    Exit,
}

/// Where the screen floats, in the LOCAL space (origin: the head position when the app started).
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// Width of the screen in metres; the height follows the picture's aspect ratio.
    pub width_m: f32,
    /// Distance in front of the start position, in metres.
    pub distance_m: f32,
    /// Height of the screen centre relative to the start position, in metres.
    pub height_m: f32,
}

/// Facts about one frame, for logging.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub should_render: bool,
    pub drew: bool,
}

struct Quad {
    swapchain: xr::Swapchain<xr::Vulkan>,
    images: Vec<vk::Image>,
    width: u32,
    height: u32,
    bgr: bool,
    /// At least one image was released: the layer can be shown.
    has_image: bool,
}

pub struct Xr {
    instance: xr::Instance,
    session: xr::Session<xr::Vulkan>,
    waiter: xr::FrameWaiter,
    stream: xr::FrameStream<xr::Vulkan>,
    space: xr::Space,
    blend: xr::EnvironmentBlendMode,
    vk: VkContext,
    running: bool,
    exiting: bool,
    events: xr::EventDataBuffer,
    quad: Option<Quad>,
    formats: Vec<i64>,
}

impl Xr {
    pub fn new(app_name: &str) -> Result<Self> {
        let entry = xr::Entry::linked(&()).context("loading the built-in OpenXR loader")?;
        let available = entry.enumerate_extensions().context("listing OpenXR extensions (is SteamVR running?)")?;
        if !available.khr_vulkan_enable2 {
            bail!("the OpenXR runtime has no XR_KHR_vulkan_enable2");
        }
        let mut ext = xr::ExtensionSet::default();
        ext.khr_vulkan_enable2 = true;
        let instance = entry.create_instance(
            &xr::ApplicationInfo {
                application_name: app_name,
                application_version: 1,
                engine_name: "screenpane",
                engine_version: 1,
                api_version: xr::Version::new(1, 0, 0),
            },
            &ext,
            &[],
            &(),
        ).context("creating the OpenXR instance")?;
        let props = instance.properties()?;
        info!("OpenXR runtime: {} {}", props.runtime_name, props.runtime_version);
        let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY).context("no headset (HMD) found")?;
        let sys_props = instance.system_properties(system)?;
        info!("system: {} (max swapchain {}x{}, {} layers)", sys_props.system_name,
            sys_props.graphics_properties.max_swapchain_image_width,
            sys_props.graphics_properties.max_swapchain_image_height, sys_props.graphics_properties.max_layer_count);
        let blend = instance.enumerate_environment_blend_modes(system, VIEW_TYPE)?[0];

        let reqs = instance.graphics_requirements::<xr::Vulkan>(system)?;
        let want = xr::Version::new(1, 1, 0);
        if want < reqs.min_api_version_supported || want.major() > reqs.max_api_version_supported.major() {
            bail!("the runtime needs Vulkan {}..{}", reqs.min_api_version_supported, reqs.max_api_version_supported);
        }

        #[allow(clippy::missing_transmute_annotations)]
        let vk_ctx = unsafe {
            let entry = ash::Entry::load().context("loading libvulkan")?;
            let app = vk::ApplicationInfo::default().api_version(VK_VERSION);
            let gipa = std::mem::transmute(entry.static_fn().get_instance_proc_addr);
            let raw_instance = instance
                .create_vulkan_instance(system, gipa,
                    &vk::InstanceCreateInfo::default().application_info(&app) as *const _ as *const _)
                .context("OpenXR: creating the Vulkan instance")?
                .map_err(vk::Result::from_raw)
                .context("Vulkan: creating the instance")?;
            let vk_instance = ash::Instance::load(entry.static_fn(), vk::Instance::from_raw(raw_instance as _));
            let physical_device = vk::PhysicalDevice::from_raw(
                instance.vulkan_graphics_device(system, vk_instance.handle().as_raw() as _)? as _);
            let dev_props = vk_instance.get_physical_device_properties(physical_device);
            let name = dev_props.device_name_as_c_str().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
            info!("Vulkan device: {name}");
            let queue_family_index = vk_instance
                .get_physical_device_queue_family_properties(physical_device)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE))
                .context("no Vulkan queue with graphics and compute")? as u32;
            let raw_device = instance
                .create_vulkan_device(system, gipa, physical_device.as_raw() as _,
                    &vk::DeviceCreateInfo::default().queue_create_infos(&[vk::DeviceQueueCreateInfo::default()
                        .queue_family_index(queue_family_index).queue_priorities(&[1.0])]) as *const _ as *const _)
                .context("OpenXR: creating the Vulkan device")?
                .map_err(vk::Result::from_raw)
                .context("Vulkan: creating the device")?;
            let device = ash::Device::load(vk_instance.fp_v1_0(), vk::Device::from_raw(raw_device as _));
            let queue = device.get_device_queue(queue_family_index, 0);
            VkContext { instance: vk_instance, physical_device, device, queue, queue_family_index }
        };

        let (session, waiter, stream) = unsafe {
            instance.create_session::<xr::Vulkan>(system, &xr::vulkan::SessionCreateInfo {
                instance: vk_ctx.instance.handle().as_raw() as _,
                physical_device: vk_ctx.physical_device.as_raw() as _,
                device: vk_ctx.device.handle().as_raw() as _,
                queue_family_index: vk_ctx.queue_family_index,
                queue_index: 0,
            })
        }.context("creating the OpenXR session")?;
        let space = session.create_reference_space(xr::ReferenceSpaceType::LOCAL, xr::Posef::IDENTITY)?;
        let formats: Vec<i64> = session.enumerate_swapchain_formats()?.into_iter().map(|f| f as i64).collect();
        debug!("swapchain formats: {formats:?}");

        Ok(Self {
            instance, session, waiter, stream, space, blend, vk: vk_ctx, running: false, exiting: false,
            events: xr::EventDataBuffer::new(), quad: None, formats,
        })
    }

    pub fn vk(&self) -> &VkContext {
        &self.vk
    }

    /// Handles runtime events (session state). Call once per loop.
    pub fn poll(&mut self) -> Result<Status> {
        while let Some(event) = self.instance.poll_event(&mut self.events)? {
            match event {
                xr::Event::SessionStateChanged(e) => {
                    info!("XR session state: {:?}", e.state());
                    match e.state() {
                        xr::SessionState::READY => {
                            self.session.begin(VIEW_TYPE)?;
                            self.running = true;
                        }
                        xr::SessionState::STOPPING => {
                            self.session.end()?;
                            self.running = false;
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => return Ok(Status::Exit),
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => return Ok(Status::Exit),
                xr::Event::EventsLost(e) => warn!("lost {} XR events", e.lost_event_count()),
                _ => {}
            }
        }
        Ok(if self.running { Status::Running } else { Status::Idle })
    }

    /// Asks the runtime to end the session; `poll` then returns `Exit`.
    pub fn request_exit(&mut self) -> Result<()> {
        if self.exiting {
            return Ok(());
        }
        self.exiting = true;
        match self.session.request_exit() {
            Ok(()) | Err(xr::sys::Result::ERROR_SESSION_NOT_RUNNING) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Makes sure the quad swapchain has this size (the canvas size).
    pub fn ensure_quad(&mut self, width: u32, height: u32) -> Result<()> {
        if self.quad.as_ref().is_some_and(|q| q.width == width && q.height == height) {
            return Ok(());
        }
        // R8G8B8A8_SRGB, then B8G8R8A8_SRGB: the converter writes sRGB-encoded bytes.
        let (format, bgr) = [(vk::Format::R8G8B8A8_SRGB, false), (vk::Format::B8G8R8A8_SRGB, true)]
            .into_iter()
            .find(|(f, _)| self.formats.contains(&(f.as_raw() as i64)))
            .with_context(|| format!("no sRGB RGBA/BGRA swapchain format in {:?}", self.formats))?;
        let swapchain = self.session.create_swapchain(&xr::SwapchainCreateInfo {
            create_flags: xr::SwapchainCreateFlags::EMPTY,
            usage_flags: xr::SwapchainUsageFlags::TRANSFER_DST | xr::SwapchainUsageFlags::COLOR_ATTACHMENT
                | xr::SwapchainUsageFlags::SAMPLED,
            format: format.as_raw() as _,
            sample_count: 1,
            width,
            height,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        }).with_context(|| format!("creating a {width}x{height} quad swapchain"))?;
        let images = swapchain.enumerate_images()?.into_iter().map(vk::Image::from_raw).collect::<Vec<_>>();
        info!("quad swapchain {width}x{height} {format:?}, {} images", images.len());
        self.quad = Some(Quad { swapchain, images, width, height, bgr, has_image: false });
        Ok(())
    }

    /// One XR frame. If `draw` is given and the runtime wants a frame, a swapchain image is acquired and passed to
    /// it as `(image, bgr)`; `draw` must submit its GPU work before it returns. The quad is shown once any image
    /// was drawn.
    ///
    /// `force`: draw even when the runtime does not want a frame (debug: tests the GPU path with the headset off).
    pub fn frame(&mut self, placement: Placement, draw: Option<&mut dyn FnMut(vk::Image, bool) -> Result<()>>,
        force: bool) -> Result<FrameInfo> {
        let state = self.waiter.wait()?;
        self.stream.begin()?;
        let mut info = FrameInfo { should_render: state.should_render, drew: false };
        if (state.should_render || force)
            && let (Some(quad), Some(draw)) = (self.quad.as_mut(), draw)
        {
            let index = quad.swapchain.acquire_image()?;
            quad.swapchain.wait_image(xr::Duration::INFINITE)?;
            let result = draw(quad.images[index as usize], quad.bgr);
            quad.swapchain.release_image()?;
            result?;
            quad.has_image = true;
            info.drew = true;
        }
        match self.quad.as_ref().filter(|q| q.has_image && state.should_render) {
            Some(q) => {
                let aspect = q.height as f32 / q.width as f32;
                let layer = xr::CompositionLayerQuad::new()
                    .space(&self.space)
                    .eye_visibility(xr::EyeVisibility::BOTH)
                    .sub_image(xr::SwapchainSubImage::new()
                        .swapchain(&q.swapchain)
                        .image_array_index(0)
                        .image_rect(xr::Rect2Di {
                            offset: xr::Offset2Di { x: 0, y: 0 },
                            extent: xr::Extent2Di { width: q.width as i32, height: q.height as i32 },
                        }))
                    .pose(xr::Posef {
                        orientation: xr::Quaternionf::IDENTITY,
                        position: xr::Vector3f { x: 0.0, y: placement.height_m, z: -placement.distance_m },
                    })
                    .size(xr::Extent2Df { width: placement.width_m, height: placement.width_m * aspect });
                self.stream.end(state.predicted_display_time, self.blend, &[&layer])?;
            }
            None => self.stream.end(state.predicted_display_time, self.blend, &[])?,
        }
        Ok(info)
    }
}

impl Drop for Xr {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vk.device.device_wait_idle();
        }
        // The swapchain and session must go before the Vulkan device.
        self.quad = None;
    }
}
