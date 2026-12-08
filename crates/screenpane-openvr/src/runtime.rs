// SPDX-License-Identifier: AGPL-3.0-or-later
//! A small safe layer over OpenVR's C function tables: `Runtime` (start and stop) and `Overlay` (one overlay).
//! Every call checks its error code and puts the call name in the error.

use std::ffi::{CStr, CString, c_char, c_void};
use std::rc::Rc;

use anyhow::{Context, Result, anyhow, bail};
use tracing::{debug, info};

use crate::sys;

pub use crate::sys::HmdMatrix34_t;

/// Which tracking space an absolute transform is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Universe {
    Seated,
    Standing,
}

impl Universe {
    pub(crate) fn raw(self) -> sys::ETrackingUniverseOrigin {
        match self {
            Universe::Seated => sys::ETrackingUniverseOrigin_TrackingUniverseSeated,
            Universe::Standing => sys::ETrackingUniverseOrigin_TrackingUniverseStanding,
        }
    }
}

/// Calls a function of a table. A missing function is an error, not a panic.
macro_rules! call {
    ($table:expr, $name:ident ( $($arg:expr),* $(,)? )) => {{
        let table = unsafe { &*$table };
        let f = table.$name.ok_or_else(|| anyhow!(concat!("OpenVR function ", stringify!($name), " is missing")))?;
        unsafe { f($($arg),*) }
    }};
}
pub(crate) use call;

// The versions of the vendored `openvr_capi.h` (a test checks it). With any other version SteamVR gives a table with
// another layout and no error, and each call then goes to a wrong function.
const SYSTEM: &str = "IVRSystem_026";
const COMPOSITOR: &str = "IVRCompositor_029";
const OVERLAY: &str = "IVROverlay_028";
const INPUT: &str = "IVRInput_011";
const APPLICATIONS: &str = "IVRApplications_008";

/// Gets one function table: `VR_GetGenericInterface("FnTable:<version>")`.
fn fn_table<T>(version: &str) -> Result<*const T> {
    let name = CString::new(format!("FnTable:{version}"))?;
    let mut err = sys::EVRInitError_VRInitError_None;
    let p = unsafe { sys::VR_GetGenericInterface(name.as_ptr(), &mut err) };
    if err != sys::EVRInitError_VRInitError_None || p == 0 {
        bail!("VR_GetGenericInterface({version}): {}", init_error_text(err));
    }
    Ok(p as *const T)
}

fn init_error_text(err: sys::EVRInitError) -> String {
    let p = unsafe { sys::VR_GetVRInitErrorAsEnglishDescription(err) };
    let text = if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
    format!("{text} (error {err})")
}

/// OpenVR started as an overlay application. Shuts OpenVR down on drop. Only one can exist at a time.
pub struct Runtime {
    system: *const sys::VR_IVRSystem_FnTable,
    compositor: *const sys::VR_IVRCompositor_FnTable,
    pub(crate) overlay: *const sys::VR_IVROverlay_FnTable,
    input: *const sys::VR_IVRInput_FnTable,
    applications: *const sys::VR_IVRApplications_FnTable,
}

impl Runtime {
    /// Connects to SteamVR as `VRApplication_Overlay` (SteamVR is started if needed, but it must be installed).
    pub fn start() -> Result<Self> {
        let mut err = sys::EVRInitError_VRInitError_None;
        unsafe { sys::VR_InitInternal2(&mut err, sys::EVRApplicationType_VRApplication_Overlay, std::ptr::null()) };
        if err != sys::EVRInitError_VRInitError_None {
            bail!("cannot connect to SteamVR as an overlay (is SteamVR running?): {}", init_error_text(err));
        }
        // From here on, Drop shuts OpenVR down, also when a table is missing.
        let mut rt = Runtime { system: std::ptr::null(), compositor: std::ptr::null(), overlay: std::ptr::null(),
            input: std::ptr::null(), applications: std::ptr::null() };
        rt.system = fn_table(SYSTEM)?;
        rt.compositor = fn_table(COMPOSITOR)?;
        rt.overlay = fn_table(OVERLAY)?;
        rt.input = fn_table(INPUT)?;
        rt.applications = fn_table(APPLICATIONS)?;
        info!("OpenVR started as an overlay application");
        Ok(rt)
    }

    /// True while the SteamVR dashboard is open.
    pub fn is_dashboard_visible(&self) -> Result<bool> {
        Ok(call!(self.overlay, IsDashboardVisible()))
    }

    /// The raw IVRInput table (for the controller step).
    pub fn input(&self) -> *const sys::VR_IVRInput_FnTable {
        self.input
    }

    /// Pose of tracked device 0 (the headset) in `universe`; None if the pose is not valid yet.
    pub fn hmd_pose(&self, universe: Universe) -> Result<Option<HmdMatrix34_t>> {
        let mut poses = [unsafe { std::mem::zeroed::<sys::TrackedDevicePose_t>() }; 1];
        call!(self.system, GetDeviceToAbsoluteTrackingPose(universe.raw(), 0.0, poses.as_mut_ptr(), 1));
        Ok(poses[0].bPoseIsValid.then_some(poses[0].mDeviceToAbsoluteTracking))
    }

    /// The Vulkan physical device the compositor wants, as a raw handle (0 if SteamVR gives none).
    pub fn output_device(&self, instance: u64) -> Result<u64> {
        let mut dev = 0u64;
        call!(self.system, GetOutputDevice(&mut dev, sys::ETextureType_TextureType_Vulkan, instance as usize as *mut _));
        Ok(dev)
    }

    /// Instance extensions the compositor needs.
    pub fn vulkan_instance_extensions(&self) -> Result<Vec<CString>> {
        let n = call!(self.compositor, GetVulkanInstanceExtensionsRequired(std::ptr::null_mut(), 0));
        let mut buf = vec![0u8; n as usize];
        call!(self.compositor, GetVulkanInstanceExtensionsRequired(buf.as_mut_ptr() as *mut c_char, n));
        Ok(split_extensions(&buf))
    }

    /// Device extensions the compositor needs on `physical_device` (a raw handle).
    pub fn vulkan_device_extensions(&self, physical_device: u64) -> Result<Vec<CString>> {
        let pd = physical_device as usize as *mut sys::VkPhysicalDevice_T;
        let n = call!(self.compositor, GetVulkanDeviceExtensionsRequired(pd, std::ptr::null_mut(), 0));
        let mut buf = vec![0u8; n as usize];
        call!(self.compositor, GetVulkanDeviceExtensionsRequired(pd, buf.as_mut_ptr() as *mut c_char, n));
        Ok(split_extensions(&buf))
    }

    /// For each connected device: (index, device class number, controller type string, empty if none).
    pub fn connected_devices(&self) -> Result<Vec<(u32, i32, String)>> {
        let mut out = Vec::new();
        for i in 0..sys::k_unMaxTrackedDeviceCount as u32 {
            if !call!(self.system, IsTrackedDeviceConnected(i)) {
                continue;
            }
            let class = call!(self.system, GetTrackedDeviceClass(i)) as i32;
            let text = self.controller_type(i);
            out.push((i, class, text));
        }
        Ok(out)
    }

    /// The controller type string of a tracked device (for example "oculus_touch"); empty if it has none.
    pub fn controller_type(&self, device: u32) -> String {
        let Some(f) = (unsafe { &*self.system }).GetStringTrackedDeviceProperty else { return String::new() };
        let mut perr = sys::ETrackedPropertyError_TrackedProp_Success;
        let mut buf = [0u8; 256];
        unsafe {
            f(device, sys::ETrackedDeviceProperty_Prop_ControllerType_String, buf.as_mut_ptr() as *mut c_char,
                buf.len() as u32, &mut perr)
        };
        if perr == sys::ETrackedPropertyError_TrackedProp_Success {
            CStr::from_bytes_until_nul(&buf).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default()
        } else {
            String::new()
        }
    }

    /// State of the scene application (the game or app below the overlays): number and name.
    pub fn scene_application_state(&self) -> Result<(i32, String)> {
        let state = call!(self.applications, GetSceneApplicationState());
        let p = call!(self.applications, GetSceneApplicationStateNameFromEnum(state));
        let name = if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() };
        Ok((state as i32, name))
    }

    /// True if a scene application is starting or running.
    pub fn scene_app_running(&self) -> Result<bool> {
        let (s, _) = self.scene_application_state()?;
        Ok(s == sys::EVRSceneApplicationState_Starting as i32 || s == sys::EVRSceneApplicationState_Running as i32)
    }

    /// Waits for the overlay frame sync (`IVROverlay::WaitFrameSync`). A timeout is not an error: it gives false.
    pub fn wait_frame_sync(&self, timeout_ms: u32) -> Result<bool> {
        let e = call!(self.overlay, WaitFrameSync(timeout_ms));
        Ok(e == sys::EVROverlayError_VROverlayError_None)
    }

    /// The next system event: its type (`EVREventType`), or None when the queue is empty.
    pub fn poll_event(&self) -> Result<Option<u32>> {
        let mut ev = unsafe { std::mem::zeroed::<sys::VREvent_t>() };
        let got = call!(self.system, PollNextEvent(&mut ev, std::mem::size_of::<sys::VREvent_t>() as u32));
        Ok(got.then_some(ev.eventType))
    }

    /// Tells SteamVR that this application has seen `VREvent_Quit` and is exiting.
    pub fn acknowledge_quit(&self) -> Result<()> {
        call!(self.system, AcknowledgeQuit_Exiting());
        Ok(())
    }

    /// Activity level of a tracked device (`EDeviceActivityLevel`); for the headset (device 0), user interaction
    /// means it is worn.
    pub fn activity_level(&self, device: u32) -> Result<sys::EDeviceActivityLevel> {
        Ok(call!(self.system, GetTrackedDeviceActivityLevel(device)))
    }

    /// Compositor tables are in use for the Vulkan strings only; the compositor handle for later steps.
    pub fn compositor(&self) -> *const sys::VR_IVRCompositor_FnTable {
        self.compositor
    }
}

fn split_extensions(buf: &[u8]) -> Vec<CString> {
    let text = CStr::from_bytes_until_nul(buf).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
    text.split_whitespace().filter_map(|s| CString::new(s).ok()).collect()
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe { sys::VR_ShutdownInternal() };
        debug!("OpenVR shut down");
    }
}

/// The colour space of a texture given to `Overlay::set_vulkan_texture`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Auto,
    /// The bytes are sRGB-encoded (gamma): the format is UNORM and no GPU decode is wanted.
    Gamma,
}

/// One overlay. Destroyed on drop. Holds the `Runtime` (shared), so OpenVR stays up until the last overlay is gone.
pub struct Overlay {
    rt: Rc<Runtime>,
    pub(crate) handle: sys::VROverlayHandle_t,
}

impl Overlay {
    /// `key` is unique per overlay (for example "screenpane.screen0"); `name` shows in SteamVR's UI.
    pub fn create(rt: &Rc<Runtime>, key: &str, name: &str) -> Result<Self> {
        let (key, name) = (CString::new(key)?, CString::new(name)?);
        let mut handle = 0;
        let e = call!(rt.overlay, CreateOverlay(key.as_ptr() as *mut c_char, name.as_ptr() as *mut c_char, &mut handle));
        rt.check(e, "CreateOverlay")?;
        Ok(Self { rt: rt.clone(), handle })
    }

    /// Takes over a handle made by another call (`CreateDashboardOverlay`). Destroyed on drop, like `create`.
    pub(crate) fn from_handle(rt: &Rc<Runtime>, handle: sys::VROverlayHandle_t) -> Self {
        Self { rt: rt.clone(), handle }
    }

    pub fn set_width_meters(&self, meters: f32) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlayWidthInMeters(self.handle, meters));
        self.rt.check(e, "SetOverlayWidthInMeters")
    }

    /// Width of one texel divided by its height (1.0 = square). The overlay's height is its width times the
    /// texture's height / width, divided by this.
    pub fn set_texel_aspect(&self, aspect: f32) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlayTexelAspect(self.handle, aspect));
        self.rt.check(e, "SetOverlayTexelAspect")
    }

    /// Sets or clears an overlay flag (`sys::VROverlayFlags_*`).
    pub fn set_flag(&self, flag: sys::VROverlayFlags, on: bool) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlayFlag(self.handle, flag, on));
        self.rt.check(e, "SetOverlayFlag")
    }

    /// 0.0 = flat, 1.0 = a closed cylinder.
    pub fn set_curvature(&self, curvature: f32) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlayCurvature(self.handle, curvature));
        self.rt.check(e, "SetOverlayCurvature")
    }

    pub fn set_transform_absolute(&self, universe: Universe, mut m: HmdMatrix34_t) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlayTransformAbsolute(self.handle, universe.raw(), &mut m));
        self.rt.check(e, "SetOverlayTransformAbsolute")
    }

    /// The part of the texture to show, in 0..1 (u_min, v_min is the top left corner).
    pub fn set_texture_bounds(&self, u_min: f32, v_min: f32, u_max: f32, v_max: f32) -> Result<()> {
        let mut b = sys::VRTextureBounds_t { uMin: u_min, vMin: v_min, uMax: u_max, vMax: v_max };
        let e = call!(self.rt.overlay, SetOverlayTextureBounds(self.handle, &mut b));
        self.rt.check(e, "SetOverlayTextureBounds")
    }

    pub fn set_sort_order(&self, order: u32) -> Result<()> {
        let e = call!(self.rt.overlay, SetOverlaySortOrder(self.handle, order));
        self.rt.check(e, "SetOverlaySortOrder")
    }

    pub fn show(&self) -> Result<()> {
        let e = call!(self.rt.overlay, ShowOverlay(self.handle));
        self.rt.check(e, "ShowOverlay")
    }

    pub fn hide(&self) -> Result<()> {
        let e = call!(self.rt.overlay, HideOverlay(self.handle));
        self.rt.check(e, "HideOverlay")
    }

    /// Gives SteamVR the picture. `vk` must be the context made by `vulkan::make_vulkan` (the same device).
    /// See `crate::vulkan` for the layout and usage flags the image needs.
    pub fn set_vulkan_texture(&self, vk: &screenpane_render::VkContext, image: ash::vk::Image, width: u32,
        height: u32, format: ash::vk::Format, color_space: ColorSpace) -> Result<()> {
        use ash::vk::Handle;
        let mut data = sys::VRVulkanTextureData_t {
            m_nImage: image.as_raw(),
            m_pDevice: vk.device.handle().as_raw() as usize as *mut _,
            m_pPhysicalDevice: vk.physical_device.as_raw() as usize as *mut _,
            m_pInstance: vk.instance.handle().as_raw() as usize as *mut _,
            m_pQueue: vk.queue.as_raw() as usize as *mut _,
            m_nQueueFamilyIndex: vk.queue_family_index,
            m_nWidth: width,
            m_nHeight: height,
            m_nFormat: format.as_raw() as u32,
            m_nSampleCount: 1,
        };
        let mut tex = sys::Texture_t {
            handle: &mut data as *mut _ as *mut c_void,
            eType: sys::ETextureType_TextureType_Vulkan,
            eColorSpace: match color_space {
                ColorSpace::Auto => sys::EColorSpace_ColorSpace_Auto,
                ColorSpace::Gamma => sys::EColorSpace_ColorSpace_Gamma,
            },
        };
        let e = call!(self.rt.overlay, SetOverlayTexture(self.handle, &mut tex));
        self.rt.check(e, "SetOverlayTexture")
    }
}

impl Runtime {
    pub(crate) fn check(&self, code: sys::EVROverlayError, call: &str) -> Result<()> {
        if code == sys::EVROverlayError_VROverlayError_None {
            return Ok(());
        }
        let p = unsafe { (*self.overlay).GetOverlayErrorNameFromEnum }.map(|f| unsafe { f(code) });
        let name = match p {
            Some(p) if !p.is_null() => unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        Err(anyhow!("{call} failed: {name} (error {code})")).context("OpenVR overlay call")
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let f = unsafe { (*self.rt.overlay).DestroyOverlay };
        if let Some(f) = f {
            let e = unsafe { f(self.handle) };
            if let Err(e) = self.rt.check(e, "DestroyOverlay") {
                debug!("{e:#}");
            }
        }
    }
}

/// A 3x4 matrix: rotation by `yaw` radians around Y (counter-clockwise seen from above), then `pos`.
pub fn yaw_matrix(yaw: f32, pos: [f32; 3]) -> HmdMatrix34_t {
    let (s, c) = yaw.sin_cos();
    HmdMatrix34_t { m: [[c, 0.0, s, pos[0]], [0.0, 1.0, 0.0, pos[1]], [-s, 0.0, c, pos[2]]] }
}

/// Where to put an overlay so it is in front of a head: level, yaw only, `distance` metres ahead.
/// The overlay faces the head. `head` is the head pose (device to tracking space).
pub fn in_front_of(head: &HmdMatrix34_t, distance: f32) -> HmdMatrix34_t {
    let m = &head.m;
    // The head looks along -Z of its own space. Yaw is the turn of that direction around Y.
    let yaw = m[0][2].atan2(m[2][2]);
    let (s, c) = yaw.sin_cos();
    let pos = [m[0][3] - s * distance, m[1][3], m[2][3] - c * distance];
    yaw_matrix(yaw, pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_versions_are_those_of_the_header() {
        let header = include_str!("../openvr/headers/openvr_capi.h");
        for v in [SYSTEM, COMPOSITOR, OVERLAY, INPUT, APPLICATIONS] {
            let name = v.split('_').next().unwrap();
            let line = format!("{name}_Version = \"{v}\";");
            assert!(header.contains(&line), "{v} is not the version in openvr_capi.h");
        }
    }

    #[test]
    fn identity_head_puts_overlay_ahead_on_minus_z() {
        let head = yaw_matrix(0.0, [0.5, 1.6, 0.0]);
        let o = in_front_of(&head, 1.2);
        assert!((o.m[0][3] - 0.5).abs() < 1e-6);
        assert!((o.m[1][3] - 1.6).abs() < 1e-6);
        assert!((o.m[2][3] + 1.2).abs() < 1e-6);
        assert!((o.m[0][0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn turned_head_puts_overlay_on_its_line_of_sight() {
        // Head turned 90 degrees left: it looks along -X.
        let head = yaw_matrix(std::f32::consts::FRAC_PI_2, [0.0, 1.5, 0.0]);
        let o = in_front_of(&head, 2.0);
        assert!((o.m[0][3] + 2.0).abs() < 1e-5, "x = {}", o.m[0][3]);
        assert!(o.m[2][3].abs() < 1e-5);
        // The overlay normal (its +Z column) points back to the head: +X.
        assert!((o.m[0][2] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn extension_list_is_split() {
        let l = split_extensions(b"VK_KHR_a VK_KHR_b\0");
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].to_str().unwrap(), "VK_KHR_b");
    }
}
