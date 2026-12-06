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
use screenpane_input::{Hand, Quat, Ray, Screen, Vec3};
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

/// Size of the cursor image in pixels.
const CURSOR_PX: u32 = 64;

/// What to show this frame.
#[derive(Clone, Debug)]
pub struct FrameInput {
    /// The panels (in the LOCAL space: origin at the head position when the app started), each showing its part
    /// of the canvas.
    pub panels: Vec<Screen>,
    /// The cursor; None hides it.
    pub cursor: Option<CursorDraw>,
    /// The menu panel (drawn with `draw_panel(UiPanel::Menu, ..)`); None hides it.
    pub menu: Option<Screen>,
    /// The stats panel (`UiPanel::Stats`); None hides it.
    pub stats: Option<Screen>,
    /// The keyboard panel (`UiPanel::Keyboard`); None hides it. The panel's `pitch` leans it back like a keyboard.
    pub keyboard: Option<Screen>,
    /// Cursor diameter in metres.
    pub cursor_m: f32,
    /// Draw even when the runtime does not want a frame (debug: GPU path with the headset off).
    pub force: bool,
    /// Show the room behind the screen (ALPHA_BLEND), if the runtime offers it; else a black background.
    pub passthrough: bool,
}

/// Where and how to draw the cursor.
#[derive(Clone, Copy, Debug)]
pub struct CursorDraw {
    /// The pointer position in space (the shape's hotspot goes here), on a panel turned by `yaw`.
    pub at: Vec3,
    pub yaw: f32,
    /// The Mac's cursor shape (an id given to `set_cursor_shape`) and metres per shape pixel; None draws the dot.
    pub shape: Option<(u32, f32)>,
}

/// A panel drawn by the app's own UI code (egui), each with its own swapchain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPanel {
    Menu = 0,
    Stats = 1,
    Keyboard = 2,
}

/// A UI panel's swapchain.
struct MenuQuad {
    swapchain: xr::Swapchain<xr::Vulkan>,
    width: u32,
    height: u32,
    has_image: bool,
}

/// A cursor shape from the Mac, as a static image.
struct Shape {
    swapchain: xr::Swapchain<xr::Vulkan>,
    width: u32,
    height: u32,
    hotspot: (u32, u32),
}

/// Facts about one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub should_render: bool,
    pub drew: bool,
    /// Controllers [left, right], read at the predicted display time (only while the session has focus).
    pub hands: [Hand; 2],
    /// Seconds since the previous frame's predicted display time.
    pub dt: f32,
    /// Head pose (the view space), looking down its -Z.
    pub head: Option<Ray>,
}

/// Controller actions: aim pose, trigger (select), second button, thumbstick. Subaction paths: left, right.
struct Controls {
    set: xr::ActionSet,
    aim: xr::Action<xr::Posef>,
    select: xr::Action<bool>,
    /// Analog trigger, 0..1: the pointer freezes when the finger starts to pull (screenpane-input).
    select_value: xr::Action<f32>,
    secondary: xr::Action<bool>,
    scroll: xr::Action<xr::Vector2f>,
    /// Grip (move the screen) and thumbstick click (recentre).
    squeeze: xr::Action<f32>,
    stick_click: xr::Action<bool>,
    menu: xr::Action<bool>,
    hands: [xr::Path; 2],
    aim_spaces: [xr::Space; 2],
}

impl Controls {
    fn new(instance: &xr::Instance, session: &xr::Session<xr::Vulkan>) -> Result<Self> {
        let path = |p: &str| instance.string_to_path(p);
        let hands = [path("/user/hand/left")?, path("/user/hand/right")?];
        let set = instance.create_action_set("screenpane", "ScreenPane", 0)?;
        let aim = set.create_action::<xr::Posef>("aim", "Aim", &hands)?;
        let select = set.create_action::<bool>("click", "Click", &hands)?;
        let select_value = set.create_action::<f32>("click_value", "Click pressure", &hands)?;
        let secondary = set.create_action::<bool>("right_click", "Right click", &hands)?;
        let scroll = set.create_action::<xr::Vector2f>("scroll", "Scroll", &hands)?;
        let squeeze = set.create_action::<f32>("grip", "Move the screen", &hands)?;
        let stick_click = set.create_action::<bool>("recentre", "Recentre", &hands)?;
        let menu = set.create_action::<bool>("menu", "Menu", &hands)?;

        // Profiles SteamVR can map to most controllers. On the Steam Frame SteamVR uses oculus/touch_controller
        // (logged 2026-11-23). A profile the runtime rejects is skipped.
        let suggest = |profile: &str, binds: &[xr::Binding<'_>]| -> Result<()> {
            match instance.suggest_interaction_profile_bindings(path(profile)?, binds) {
                Ok(()) => debug!("bindings suggested for {profile}"),
                Err(e) => warn!("bindings for {profile} not accepted: {e}"),
            }
            Ok(())
        };
        let (l, r) = ("/user/hand/left/input", "/user/hand/right/input");
        let p = |hand: &str, input: &str| path(&format!("{hand}/{input}"));
        suggest("/interaction_profiles/khr/simple_controller", &[
            xr::Binding::new(&aim, p(l, "aim/pose")?), xr::Binding::new(&aim, p(r, "aim/pose")?),
            xr::Binding::new(&select, p(l, "select/click")?), xr::Binding::new(&select, p(r, "select/click")?),
            xr::Binding::new(&menu, p(l, "menu/click")?), xr::Binding::new(&menu, p(r, "menu/click")?),
        ])?;
        suggest("/interaction_profiles/valve/index_controller", &[
            xr::Binding::new(&aim, p(l, "aim/pose")?), xr::Binding::new(&aim, p(r, "aim/pose")?),
            xr::Binding::new(&select, p(l, "trigger/click")?), xr::Binding::new(&select, p(r, "trigger/click")?),
            xr::Binding::new(&select_value, p(l, "trigger/value")?),
            xr::Binding::new(&select_value, p(r, "trigger/value")?),
            xr::Binding::new(&secondary, p(l, "b/click")?), xr::Binding::new(&secondary, p(r, "b/click")?),
            xr::Binding::new(&scroll, p(l, "thumbstick")?), xr::Binding::new(&scroll, p(r, "thumbstick")?),
            xr::Binding::new(&squeeze, p(l, "squeeze/value")?), xr::Binding::new(&squeeze, p(r, "squeeze/value")?),
            xr::Binding::new(&stick_click, p(l, "thumbstick/click")?),
            xr::Binding::new(&stick_click, p(r, "thumbstick/click")?),
        ])?;
        suggest("/interaction_profiles/oculus/touch_controller", &[
            xr::Binding::new(&aim, p(l, "aim/pose")?), xr::Binding::new(&aim, p(r, "aim/pose")?),
            xr::Binding::new(&select, p(l, "trigger/value")?), xr::Binding::new(&select, p(r, "trigger/value")?),
            xr::Binding::new(&select_value, p(l, "trigger/value")?),
            xr::Binding::new(&select_value, p(r, "trigger/value")?),
            xr::Binding::new(&secondary, p(l, "y/click")?), xr::Binding::new(&secondary, p(r, "b/click")?),
            // The left controller's menu button (the right one belongs to the system).
            xr::Binding::new(&menu, p(l, "menu/click")?),
            xr::Binding::new(&scroll, p(l, "thumbstick")?), xr::Binding::new(&scroll, p(r, "thumbstick")?),
            xr::Binding::new(&squeeze, p(l, "squeeze/value")?), xr::Binding::new(&squeeze, p(r, "squeeze/value")?),
            xr::Binding::new(&stick_click, p(l, "thumbstick/click")?),
            xr::Binding::new(&stick_click, p(r, "thumbstick/click")?),
        ])?;
        session.attach_action_sets(&[&set])?;
        let aim_spaces = [
            aim.create_space(session, hands[0], xr::Posef::IDENTITY)?,
            aim.create_space(session, hands[1], xr::Posef::IDENTITY)?,
        ];
        Ok(Self { set, aim, select, select_value, secondary, scroll, squeeze, stick_click, menu, hands, aim_spaces })
    }

    fn read(&self, session: &xr::Session<xr::Vulkan>, base: &xr::Space, time: xr::Time) -> Result<[Hand; 2]> {
        session.sync_actions(&[(&self.set).into()])?;
        let mut out = [Hand::default(); 2];
        for (i, hand) in out.iter_mut().enumerate() {
            let sub = self.hands[i];
            let loc = self.aim_spaces[i].locate(base, time)?;
            let ok = xr::SpaceLocationFlags::POSITION_VALID | xr::SpaceLocationFlags::ORIENTATION_VALID;
            if self.aim.is_active(session, sub)? && loc.location_flags.contains(ok) {
                let (p, o) = (loc.pose.position, loc.pose.orientation);
                hand.ray = Some(Ray {
                    position: Vec3 { x: p.x, y: p.y, z: p.z },
                    orientation: Quat { x: o.x, y: o.y, z: o.z, w: o.w },
                });
            }
            let sel = self.select.state(session, sub)?;
            hand.select = sel.is_active && sel.current_state;
            let val = self.select_value.state(session, sub)?;
            // A profile without an analog trigger (simple controller): 0 or 1 from the click.
            hand.select_value = if val.is_active { val.current_state } else { hand.select as u8 as f32 };
            let sec = self.secondary.state(session, sub)?;
            hand.secondary = sec.is_active && sec.current_state;
            let scr = self.scroll.state(session, sub)?;
            hand.scroll = if scr.is_active { scr.current_state.y } else { 0.0 };
            hand.stick_x = if scr.is_active { scr.current_state.x } else { 0.0 };
            let sq = self.squeeze.state(session, sub)?;
            hand.squeeze = if sq.is_active { sq.current_state } else { 0.0 };
            let sc = self.stick_click.state(session, sub)?;
            hand.stick_click = sc.is_active && sc.current_state;
            let mn = self.menu.state(session, sub)?;
            hand.menu = mn.is_active && mn.current_state;
        }
        Ok(out)
    }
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
    /// The head (VIEW reference space).
    view_space: xr::Space,
    /// Environment blend modes the runtime offers, in its order of preference.
    blend_modes: Vec<xr::EnvironmentBlendMode>,
    vk: VkContext,
    running: bool,
    exiting: bool,
    events: xr::EventDataBuffer,
    quad: Option<Quad>,
    formats: Vec<i64>,
    controls: Option<Controls>,
    focused: bool,
    last_time: Option<xr::Time>,
    cursor: Option<xr::Swapchain<xr::Vulkan>>,
    /// UI panels' swapchains, by `UiPanel`.
    ui: [Option<MenuQuad>; 3],
    /// The Mac's cursor shapes by id.
    shapes: std::collections::HashMap<u32, Shape>,
    /// A small fully transparent image: the projection layer that lets passthrough show (see `frame`).
    clear: Option<xr::Swapchain<xr::Vulkan>>,
    /// Blend mode of the last frame (logged when it changes).
    last_blend: xr::EnvironmentBlendMode,
    /// Last logged interaction profile per hand (the runtime sends many change events).
    profiles: [String; 2],
    /// The runtime's biggest swapchain image (width, height).
    max_swapchain: (u32, u32),
}

impl Xr {
    pub fn new(app_name: &str) -> Result<Self> {
        let entry = xr::Entry::linked(&()).context("loading the built-in OpenXR loader")?;
        let available = entry.enumerate_extensions().context("listing OpenXR extensions (is SteamVR running?)")?;
        if !available.khr_vulkan_enable2 {
            bail!("the OpenXR runtime has no XR_KHR_vulkan_enable2");
        }
        info!("curved layer (XR_KHR_composition_layer_cylinder): {}",
            if available.khr_composition_layer_cylinder { "available" } else { "not available" });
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
        let blend_modes = instance.enumerate_environment_blend_modes(system, VIEW_TYPE)?;
        info!("environment blend modes: {blend_modes:?}");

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
        let view_space = session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY)?;
        let formats: Vec<i64> = session.enumerate_swapchain_formats()?.into_iter().map(|f| f as i64).collect();
        debug!("swapchain formats: {formats:?}");
        let controls = Controls::new(&instance, &session)
            .inspect_err(|e| warn!("no controller input: {e:#}"))
            .ok();

        Ok(Self {
            instance, session, waiter, stream, space, view_space, blend_modes, vk: vk_ctx, running: false, exiting: false,
            events: xr::EventDataBuffer::new(), quad: None, formats, controls, focused: false, last_time: None,
            cursor: None, ui: [None, None, None], shapes: Default::default(), clear: None,
            last_blend: xr::EnvironmentBlendMode::from_raw(0), profiles: Default::default(),
            max_swapchain: (sys_props.graphics_properties.max_swapchain_image_width,
                sys_props.graphics_properties.max_swapchain_image_height),
        })
    }

    pub fn vk(&self) -> &VkContext {
        &self.vk
    }

    /// The session has input focus (the user sees this app and the controllers belong to it).
    /// The runtime's biggest swapchain image (width, height); the canvas quad must fit in it.
    pub fn max_swapchain(&self) -> (u32, u32) {
        self.max_swapchain
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Handles runtime events (session state). Call once per loop.
    pub fn poll(&mut self) -> Result<Status> {
        while let Some(event) = self.instance.poll_event(&mut self.events)? {
            match event {
                xr::Event::SessionStateChanged(e) => {
                    info!("XR session state: {:?}", e.state());
                    self.focused = e.state() == xr::SessionState::FOCUSED;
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
                xr::Event::InteractionProfileChanged(_) => self.log_profiles(),
                xr::Event::InstanceLossPending(_) => return Ok(Status::Exit),
                xr::Event::EventsLost(e) => warn!("lost {} XR events", e.lost_event_count()),
                _ => {}
            }
        }
        Ok(if self.running { Status::Running } else { Status::Idle })
    }

    /// Logs the interaction profile the runtime uses for each hand (which of our suggested bindings it took).
    /// The Steam Frame controller profile name is unverified; this answers it.
    fn log_profiles(&mut self) {
        for (i, hand) in ["/user/hand/left", "/user/hand/right"].into_iter().enumerate() {
            let profile = self.instance.string_to_path(hand)
                .and_then(|h| self.session.current_interaction_profile(h))
                .and_then(|p| if p.into_raw() == 0 { Ok("none".to_owned()) } else { self.instance.path_to_string(p) });
            match profile {
                Ok(p) if p != self.profiles[i] => {
                    info!("controller profile {hand}: {p}");
                    self.profiles[i] = p;
                }
                Ok(_) => {}
                Err(e) => warn!("controller profile {hand}: {e}"),
            }
        }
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
        // Free the old swapchain first: SteamVR refuses a new big one while the old is alive ("the runtime
        // supports no more of the requested resource", seen with two 4K-wide swapchains, 2026-11-27).
        self.quad = None;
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

    /// Makes the menu swapchain (once); see `ensure_panel`.
    pub fn ensure_menu(&mut self, width: u32, height: u32) -> Result<(Vec<vk::Image>, vk::Format, bool)> {
        self.ensure_panel(UiPanel::Menu, width, height)
    }

    /// Draws the next menu image; see `draw_panel`.
    pub fn draw_menu(&mut self, draw: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
        self.draw_panel(UiPanel::Menu, draw)
    }

    /// Makes a UI panel's swapchain (once). Returns its images, format and whether the format is sRGB, for the
    /// renderer (`screenpane_render::menu::MenuRenderer`).
    pub fn ensure_panel(&mut self, panel: UiPanel, width: u32, height: u32)
        -> Result<(Vec<vk::Image>, vk::Format, bool)> {
        let (format, srgb) = [(vk::Format::R8G8B8A8_SRGB, true), (vk::Format::B8G8R8A8_SRGB, true),
            (vk::Format::R8G8B8A8_UNORM, false)]
            .into_iter()
            .find(|(f, _)| self.formats.contains(&(f.as_raw() as i64)))
            .context("no RGBA swapchain format for the menu")?;
        if self.ui[panel as usize].is_none() {
            let swapchain = self.session.create_swapchain(&xr::SwapchainCreateInfo {
                create_flags: xr::SwapchainCreateFlags::EMPTY,
                usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED,
                format: format.as_raw() as _,
                sample_count: 1,
                width,
                height,
                face_count: 1,
                array_size: 1,
                mip_count: 1,
            }).with_context(|| format!("creating the {panel:?} swapchain"))?;
            info!("{} swapchain {width}x{height} {format:?}", format!("{panel:?}").to_lowercase());
            self.ui[panel as usize] = Some(MenuQuad { swapchain, width, height, has_image: false });
        }
        let images = self.ui[panel as usize].as_ref().map(|m| m.swapchain.enumerate_images()).transpose()?
            .unwrap_or_default().into_iter().map(vk::Image::from_raw).collect();
        Ok((images, format, srgb))
    }

    /// Draws the next image of a UI panel: `draw` gets the image index and must submit its GPU work before it
    /// returns.
    pub fn draw_panel(&mut self, panel: UiPanel, draw: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
        let m = self.ui[panel as usize].as_mut().with_context(|| format!("no {panel:?} swapchain (ensure_panel)"))?;
        let index = m.swapchain.acquire_image()?;
        m.swapchain.wait_image(xr::Duration::INFINITE)?;
        let r = draw(index as usize);
        m.swapchain.release_image()?;
        r?;
        m.has_image = true;
        Ok(())
    }

    /// The runtime can show the room behind the layers (ALPHA_BLEND).
    pub fn passthrough_available(&self) -> bool {
        self.blend_modes.contains(&xr::EnvironmentBlendMode::ALPHA_BLEND)
    }

    /// Keeps the Mac's cursor shape `id` (straight-alpha RGBA, `width` x `height`, hotspot in pixels) for
    /// `CursorDraw::shape`. Shapes are cached by id; at most 64 are kept.
    pub fn set_cursor_shape(&mut self, id: u32, width: u32, height: u32, hotspot: (u32, u32), rgba: &[u8])
        -> Result<()> {
        if width == 0 || height == 0 || rgba.len() != (width * height * 4) as usize {
            bail!("cursor shape {width}x{height} with {} bytes", rgba.len());
        }
        if self.shapes.len() >= 64 {
            self.shapes.clear();
        }
        let swapchain = self.static_image(width, height, rgba)?;
        self.shapes.insert(id, Shape { swapchain, width, height, hotspot });
        Ok(())
    }

    /// The cursor shape `id` is known (it was given to `set_cursor_shape`).
    pub fn has_cursor_shape(&self, id: u32) -> bool {
        self.shapes.contains_key(&id)
    }

    /// Makes a static image swapchain with the given RGBA pixels.
    fn static_image(&self, width: u32, height: u32, rgba: &[u8]) -> Result<xr::Swapchain<xr::Vulkan>> {
        let (format, bgr) = [(vk::Format::R8G8B8A8_SRGB, false), (vk::Format::B8G8R8A8_SRGB, true)]
            .into_iter()
            .find(|(f, _)| self.formats.contains(&(f.as_raw() as i64)))
            .context("no sRGB swapchain format for a static image")?;
        let mut sc = self.session.create_swapchain(&xr::SwapchainCreateInfo {
            create_flags: xr::SwapchainCreateFlags::STATIC_IMAGE,
            usage_flags: xr::SwapchainUsageFlags::TRANSFER_DST | xr::SwapchainUsageFlags::COLOR_ATTACHMENT
                | xr::SwapchainUsageFlags::SAMPLED,
            format: format.as_raw() as _,
            sample_count: 1,
            width,
            height,
            face_count: 1,
            array_size: 1,
            mip_count: 1,
        })?;
        let images = sc.enumerate_images()?;
        let i = sc.acquire_image()?;
        sc.wait_image(xr::Duration::INFINITE)?;
        let mut px = rgba.to_vec();
        if bgr {
            px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
        }
        let r = screenpane_render::upload_rgba_once(&self.vk, vk::Image::from_raw(images[i as usize]), width,
            height, &px);
        sc.release_image()?;
        r?;
        Ok(sc)
    }

    /// Makes the cursor swapchain (a static image: a dot). Called once, lazily.
    fn ensure_cursor(&mut self) -> Result<()> {
        if self.cursor.is_none() {
            self.cursor = Some(self.static_image(CURSOR_PX, CURSOR_PX, &screenpane_render::cursor_dot(CURSOR_PX))?);
        }
        Ok(())
    }

    /// Makes the transparent image for passthrough. Called once, lazily.
    fn ensure_clear(&mut self) -> Result<()> {
        if self.clear.is_none() {
            self.clear = Some(self.static_image(CURSOR_PX, CURSOR_PX, &vec![0u8; (CURSOR_PX * CURSOR_PX * 4) as usize])?);
        }
        Ok(())
    }

    /// One XR frame. If `draw` is given and the runtime wants a frame (or `input.force`), a swapchain image is
    /// acquired and passed to it as `(image, bgr)`; `draw` must submit its GPU work before it returns. The quad is
    /// shown once any image was drawn; the cursor dot is drawn on top of it at `input.cursor`.
    pub fn frame(&mut self, input: &FrameInput, draw: Option<&mut dyn FnMut(vk::Image, bool) -> Result<()>>)
        -> Result<FrameInfo> {
        let force = input.force;
        if input.cursor.is_some()
            && let Err(e) = self.ensure_cursor()
        {
            warn!("cursor: {e:#}");
        }
        let state = self.waiter.wait()?;
        self.stream.begin()?;
        let dt = self.last_time.map_or(0.0, |t| (state.predicted_display_time.as_nanos() - t.as_nanos()) as f32 / 1e9);
        self.last_time = Some(state.predicted_display_time);
        let mut info = FrameInfo { should_render: state.should_render, dt, ..Default::default() };
        if self.focused
            && let Some(c) = &self.controls
        {
            match c.read(&self.session, &self.space, state.predicted_display_time) {
                Ok(h) => info.hands = h,
                Err(e) => debug!("reading controllers: {e}"),
            }
        }
        if let Ok(loc) = self.view_space.locate(&self.space, state.predicted_display_time)
            && loc.location_flags.contains(xr::SpaceLocationFlags::POSITION_VALID
                | xr::SpaceLocationFlags::ORIENTATION_VALID)
        {
            let (p, o) = (loc.pose.position, loc.pose.orientation);
            info.head = Some(Ray { position: Vec3 { x: p.x, y: p.y, z: p.z },
                orientation: Quat { x: o.x, y: o.y, z: o.z, w: o.w } });
        }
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
        // Passthrough (as in f1frame, native/xr/main.cpp): ALPHA_BLEND alone shows nothing; a projection layer
        // that is fully transparent (alpha 0, BLEND_TEXTURE_SOURCE_ALPHA) must be under the other layers.
        let passthrough = input.passthrough && self.passthrough_available();
        if passthrough
            && let Err(e) = self.ensure_clear()
        {
            warn!("passthrough layer: {e:#}");
        }
        let blend = if passthrough {
            xr::EnvironmentBlendMode::ALPHA_BLEND
        } else if self.blend_modes.contains(&xr::EnvironmentBlendMode::OPAQUE) {
            xr::EnvironmentBlendMode::OPAQUE
        } else {
            self.blend_modes[0]
        };
        let small = xr::Rect2Di {
            offset: xr::Offset2Di { x: 0, y: 0 },
            extent: xr::Extent2Di { width: CURSOR_PX as i32, height: CURSOR_PX as i32 },
        };
        let views = match (&self.clear, passthrough && state.should_render) {
            (Some(_), true) => self.session.locate_views(VIEW_TYPE, state.predicted_display_time, &self.space)
                .map(|(_, v)| v)
                .inspect_err(|e| debug!("locating views: {e}"))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let proj_views: Vec<xr::CompositionLayerProjectionView<'_, xr::Vulkan>> = match &self.clear {
            Some(sc) if views.len() == 2 => views.iter().map(|v| xr::CompositionLayerProjectionView::new()
                .pose(v.pose).fov(v.fov)
                .sub_image(xr::SwapchainSubImage::new().swapchain(sc).image_array_index(0).image_rect(small)))
                .collect(),
            _ => Vec::new(),
        };
        let projection = (!proj_views.is_empty()).then(|| xr::CompositionLayerProjection::new()
            .space(&self.space)
            .layer_flags(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA)
            .views(&proj_views));

        let quad = self.quad.as_ref().filter(|q| q.has_image && state.should_render);
        let yaw_quat = |yaw: f32| xr::Quaternionf { x: 0.0, y: (yaw / 2.0).sin(), z: 0.0, w: (yaw / 2.0).cos() };
        let screens: Vec<xr::CompositionLayerQuad<'_, xr::Vulkan>> = match quad {
            Some(q) => input.panels.iter().map(|p| {
                let x0 = (p.u_range.0 * q.width as f32).round() as i32;
                let x1 = (p.u_range.1 * q.width as f32).round() as i32;
                let y0 = (p.v_range.0 * q.height as f32).round() as i32;
                let y1 = (p.v_range.1 * q.height as f32).round() as i32;
                xr::CompositionLayerQuad::new()
                    .space(&self.space)
                    .eye_visibility(xr::EyeVisibility::BOTH)
                    .sub_image(xr::SwapchainSubImage::new()
                        .swapchain(&q.swapchain)
                        .image_array_index(0)
                        .image_rect(xr::Rect2Di {
                            offset: xr::Offset2Di { x: x0, y: y0 },
                            extent: xr::Extent2Di { width: x1 - x0, height: y1 - y0 },
                        }))
                    .pose(xr::Posef {
                        orientation: yaw_quat(p.yaw),
                        position: xr::Vector3f { x: p.center.x, y: p.center.y, z: p.center.z },
                    })
                    .size(xr::Extent2Df { width: p.width_m, height: p.height_m })
            }).collect(),
            None => Vec::new(),
        };
        let cursor = match (input.cursor, quad) {
            (Some(c), Some(_)) => {
                // The Mac's shape with its hotspot on the pointer, or the dot centred on it.
                let (sc, size, offset) = match c.shape.and_then(|(id, m)| self.shapes.get(&id).map(|s| (s, m))) {
                    Some((s, m)) => (Some(&s.swapchain),
                        (s.width as f32 * m, s.height as f32 * m),
                        ((s.width as f32 / 2.0 - s.hotspot.0 as f32) * m, (s.hotspot.1 as f32 - s.height as f32 / 2.0) * m)),
                    None => (self.cursor.as_ref(), (input.cursor_m, input.cursor_m), (0.0, 0.0)),
                };
                let (w, h) = match c.shape.and_then(|(id, _)| self.shapes.get(&id)) {
                    Some(s) => (s.width as i32, s.height as i32),
                    None => (CURSOR_PX as i32, CURSOR_PX as i32),
                };
                let o = screenpane_input::rotate_y(Vec3 { x: offset.0, y: offset.1, z: 0.0 }, c.yaw);
                sc.map(|sc| xr::CompositionLayerQuad::new()
                    .space(&self.space)
                    // Straight alpha (the Mac's shapes and our dot).
                    .layer_flags(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA
                        | xr::CompositionLayerFlags::UNPREMULTIPLIED_ALPHA)
                    .eye_visibility(xr::EyeVisibility::BOTH)
                    .sub_image(xr::SwapchainSubImage::new().swapchain(sc).image_array_index(0)
                        .image_rect(xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 },
                            extent: xr::Extent2Di { width: w, height: h } }))
                    .pose(xr::Posef { orientation: yaw_quat(c.yaw),
                        position: xr::Vector3f { x: c.at.x + o.x, y: c.at.y + o.y, z: c.at.z + o.z } })
                    .size(xr::Extent2Df { width: size.0, height: size.1 }))
            }
            _ => None,
        };
        let shown = state.should_render;
        let stats = ui_quad(&self.space, input.stats.as_ref(), self.ui[UiPanel::Stats as usize].as_ref(), shown);
        let keyboard = ui_quad(&self.space, input.keyboard.as_ref(),
            self.ui[UiPanel::Keyboard as usize].as_ref(), shown);
        let menu = ui_quad(&self.space, input.menu.as_ref(), self.ui[UiPanel::Menu as usize].as_ref(), shown);
        // Bottom to top: passthrough hole, screens, stats, keyboard, menu, cursor.
        let mut layers: Vec<&xr::CompositionLayerBase<'_, xr::Vulkan>> = Vec::new();
        if let Some(l) = &projection {
            layers.push(l);
        }
        for l in &screens {
            layers.push(l);
        }
        if let Some(l) = &stats {
            layers.push(l);
        }
        if let Some(l) = &keyboard {
            layers.push(l);
        }
        if let Some(l) = &menu {
            layers.push(l);
        }
        if let Some(l) = &cursor {
            layers.push(l);
        }
        if state.should_render {
            self.stream.end(state.predicted_display_time, blend, &layers)?;
        } else {
            self.stream.end(state.predicted_display_time, blend, &[])?;
        }
        if blend != self.last_blend {
            info!("submitting blend mode {blend:?}");
            self.last_blend = blend;
        }
        Ok(info)
    }
}

/// The quad layer of a UI panel, if it is placed, drawn and the runtime wants a frame.
fn ui_quad<'a>(space: &'a xr::Space, place: Option<&Screen>, quad: Option<&'a MenuQuad>, shown: bool)
    -> Option<xr::CompositionLayerQuad<'a, xr::Vulkan>> {
    let (p, m) = (place?, quad.filter(|m| m.has_image && shown)?);
    Some(xr::CompositionLayerQuad::new()
        .space(space)
        // egui draws premultiplied alpha; the corners are transparent.
        .layer_flags(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA)
        .eye_visibility(xr::EyeVisibility::BOTH)
        .sub_image(xr::SwapchainSubImage::new().swapchain(&m.swapchain).image_array_index(0)
            .image_rect(xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 },
                extent: xr::Extent2Di { width: m.width as i32, height: m.height as i32 } }))
        .pose(xr::Posef {
            orientation: {
                let q = p.orientation();
                xr::Quaternionf { x: q.x, y: q.y, z: q.z, w: q.w }
            },
            position: xr::Vector3f { x: p.center.x, y: p.center.y, z: p.center.z },
        })
        .size(xr::Extent2Df { width: p.width_m, height: p.height_m }))
}

impl Drop for Xr {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vk.device.device_wait_idle();
        }
        // The swapchains and session must go before the Vulkan device.
        self.quad = None;
        self.cursor = None;
        self.ui = [None, None, None];
        self.shapes.clear();
        self.clear = None;
    }
}
