// SPDX-License-Identifier: AGPL-3.0-or-later
//! `Xr`: the app's XR shell, made of SteamVR overlays (ADR 0012, step 2).
//!
//! - One app-owned image per canvas column (Mac display; R8G8B8A8_UNORM, sRGB-encoded bytes). Each screen is one
//!   overlay that shows its column's image. The runtime copies the image on `SetOverlayTexture`, so it is given
//!   again only when that column changed (an idle Mac costs nothing). The converter leaves the images in
//!   TRANSFER_SRC_OPTIMAL in its own submit: the CPU does not wait for the GPU in a frame. That the runtime's
//!   copy is ordered after our work on the queue we give it is unverified (look for torn pictures).
//! - UI panels (menu, stats, keyboard) are one overlay each, with premultiplied alpha.
//! - The cursor is one overlay (straight alpha): the dot or a Mac cursor shape.
//! - The app's space is the head position when the app started, level, yaw only (like OpenXR LOCAL). Every overlay
//!   transform is `origin * pose`.
//! - Controllers: IVRInput (`crate::input`, step 3). While the SteamVR dashboard is open, `focused()` is false and
//!   `FrameInfo::hands` stay default.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ash::vk;
use screenpane_input::{Hand, Quat, Ray, Screen, Vec3};
use screenpane_render::VkContext;
use tracing::{debug, info, warn};

use crate::input::{Input, choose_high, is_holding};
use crate::runtime::{ColorSpace, HmdMatrix34_t, Overlay, Runtime, Universe};
use crate::sys;
use crate::vulkan::{LayoutMover, OverlayImage, VulkanDevice, make_vulkan};

/// The layout the `draw` callback of `Xr::frame` leaves the screen images in (SteamVR wants it at submit).
pub const SCREEN_IMAGE_LAYOUT: vk::ImageLayout = vk::ImageLayout::TRANSFER_SRC_OPTIMAL;
/// Size of the cursor dot image in pixels.
const CURSOR_PX: u32 = 64;
/// The most Mac cursor shapes kept (`set_cursor_shape`). A shape is a small GPU image (at most a few hundred KB).
const MAX_CURSOR_SHAPES: usize = 256;
/// The biggest image side we ask for.
const MAX_SIDE: u32 = 8192;
/// How long `frame` waits for the overlay frame sync.
const SYNC_TIMEOUT_MS: u32 = 20;
/// Sort order, bottom to top.
const SORT_SCREEN: u32 = 10;
const SORT_STATS: u32 = 20;
const SORT_KEYBOARD: u32 = 30;
const SORT_MENU: u32 = 40;
const SORT_CURSOR: u32 = 50;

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

/// A panel drawn by the app's own UI code (egui), each with its own image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPanel {
    Menu = 0,
    Stats = 1,
    Keyboard = 2,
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
    /// Where the time of this frame went.
    pub times: FrameTimes,
}

/// Time spent in the parts of one `Xr::frame`, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameTimes {
    /// Waiting in `WaitFrameSync` (idle time, not work).
    pub sync_ms: f32,
    /// The `draw` callback (0 when nothing was drawn).
    pub draw_ms: f32,
    /// `SetOverlayTexture` calls for the screens, and how many.
    pub texture_ms: f32,
    pub textures: u32,
    /// Placing the overlays, the cursor and the UI panels, and reading the controllers.
    pub place_ms: f32,
}

// ---- Pure parts: matrices and bounds ----

pub(crate) const IDENTITY: HmdMatrix34_t = HmdMatrix34_t { m: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] };

/// `a * b` (apply `b` first, then `a`).
pub fn mat_mul(a: &HmdMatrix34_t, b: &HmdMatrix34_t) -> HmdMatrix34_t {
    let mut m = [[0.0f32; 4]; 3];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a.m[r][0] * b.m[0][c] + a.m[r][1] * b.m[1][c] + a.m[r][2] * b.m[2][c]
                + if c == 3 { a.m[r][3] } else { 0.0 };
        }
    }
    HmdMatrix34_t { m }
}

/// The inverse of a matrix that is a rotation and a move.
pub fn rigid_inverse(a: &HmdMatrix34_t) -> HmdMatrix34_t {
    let mut m = [[0.0f32; 4]; 3];
    for r in 0..3 {
        for c in 0..3 {
            m[r][c] = a.m[c][r];
        }
        m[r][3] = -(m[r][0] * a.m[0][3] + m[r][1] * a.m[1][3] + m[r][2] * a.m[2][3]);
    }
    HmdMatrix34_t { m }
}

/// The matrix of a pose (unit quaternion and position).
pub fn mat_from_pose(q: Quat, p: Vec3) -> HmdMatrix34_t {
    let (x, y, z, w) = (q.x, q.y, q.z, q.w);
    HmdMatrix34_t { m: [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), p.x],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), p.y],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), p.z],
    ] }
}

/// The pose of a matrix.
pub fn ray_from_mat(a: &HmdMatrix34_t) -> Ray {
    let m = &a.m;
    let trace = m[0][0] + m[1][1] + m[2][2];
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        Quat { w: s / 4.0, x: (m[2][1] - m[1][2]) / s, y: (m[0][2] - m[2][0]) / s, z: (m[1][0] - m[0][1]) / s }
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        Quat { w: (m[2][1] - m[1][2]) / s, x: s / 4.0, y: (m[0][1] + m[1][0]) / s, z: (m[0][2] + m[2][0]) / s }
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        Quat { w: (m[0][2] - m[2][0]) / s, x: (m[0][1] + m[1][0]) / s, y: s / 4.0, z: (m[1][2] + m[2][1]) / s }
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        Quat { w: (m[1][0] - m[0][1]) / s, x: (m[0][2] + m[2][0]) / s, y: (m[1][2] + m[2][1]) / s, z: s / 4.0 }
    };
    Ray { position: Vec3 { x: m[0][3], y: m[1][3], z: m[2][3] }, orientation: q }
}

/// The app's origin from a head pose: at the head position, level, turned like the head (yaw only).
pub fn origin_from_head(head: &HmdMatrix34_t) -> HmdMatrix34_t {
    // The head looks along -Z of its own space: its yaw is the turn of that direction around Y.
    let yaw = head.m[0][2].atan2(head.m[2][2]);
    mat_from_pose(yaw_quat(yaw), Vec3 { x: head.m[0][3], y: head.m[1][3], z: head.m[2][3] })
}

/// A turn of `yaw` radians about +Y.
fn yaw_quat(yaw: f32) -> Quat {
    Quat { x: 0.0, y: (yaw / 2.0).sin(), z: 0.0, w: (yaw / 2.0).cos() }
}

/// OpenVR texture bounds [u_min, v_min, u_max, v_max] for a part of the canvas (v = 0 is the top row).
pub fn texture_bounds(u: (f32, f32), v: (f32, f32)) -> [f32; 4] {
    [u.0.clamp(0.0, 1.0), v.0.clamp(0.0, 1.0), u.1.clamp(0.0, 1.0), v.1.clamp(0.0, 1.0)]
}

/// The texel aspect that makes an overlay `width_m` wide and `height_m` high, when it shows `tex_w` x `tex_h`
/// texels. OpenVR gives the height as width * tex_h / tex_w / aspect.
pub fn texel_aspect(width_m: f32, height_m: f32, tex_w: f32, tex_h: f32) -> f32 {
    if width_m <= 0.0 || height_m <= 0.0 || tex_w <= 0.0 || tex_h <= 0.0 {
        return 1.0;
    }
    (width_m * tex_h) / (height_m * tex_w)
}

/// A pose in tracking space as a pose in the app space whose origin is `origin`.
fn local_from(origin: &HmdMatrix34_t, m: &HmdMatrix34_t) -> Ray {
    ray_from_mat(&mat_mul(&rigid_inverse(origin), m))
}

// ---- Overlays ----

/// The value for `SetOverlayCurvature`: `width / (2 PI r)` (`openvr.h`), 0 for a flat overlay.
pub fn overlay_curvature(width_m: f32, radius_m: Option<f32>) -> f32 {
    match radius_m {
        Some(r) if r > 0.0 && width_m > 0.0 => (width_m / (2.0 * std::f32::consts::PI * r)).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// What `frame` may do: (draw the Mac picture, show the overlays). Hidden screens (the dashboard tab) draw and show
/// nothing, also with `force`.
pub(crate) fn frame_plan(hidden: bool, should_render: bool, force: bool) -> (bool, bool) {
    (!hidden && (should_render || force), !hidden && should_render)
}

/// One overlay and what we set on it last (so we call OpenVR only when something changed).
pub(crate) struct Panel {
    pub(crate) overlay: Overlay,
    visible: bool,
    has_texture: bool,
    /// The picture number last given to `SetOverlayTexture`.
    serial: u64,
    /// The image last given to `SetOverlayTexture`.
    image: Option<vk::Image>,
    width_m: Option<f32>,
    aspect: f32,
    bounds: Option<[f32; 4]>,
    /// The curvature last given to `SetOverlayCurvature`.
    curvature: f32,
}

impl Panel {
    fn new(rt: &Rc<Runtime>, key: &str, name: &str, sort: u32, premultiplied: bool) -> Result<Self> {
        let overlay = Overlay::create(rt, key, name)?;
        overlay.set_sort_order(sort)?;
        if premultiplied {
            overlay.set_flag(sys::VROverlayFlags_IsPremultiplied, true)?;
        }
        Ok(Self { overlay, visible: false, has_texture: false, serial: 0, image: None, width_m: None, aspect: 1.0, bounds: None, curvature: 0.0 })
    }

    fn set_texture(&mut self, vk: &VkContext, image: &OverlayImage, serial: u64) -> Result<()> {
        // The bytes are sRGB-encoded in a UNORM image.
        self.overlay.set_vulkan_texture(vk, image.image, image.width, image.height, OverlayImage::FORMAT,
            ColorSpace::Gamma)?;
        self.serial = serial;
        self.image = Some(image.image);
        self.has_texture = true;
        Ok(())
    }

    /// Places the overlay. `tex` is the size of the whole image in pixels.
    fn update(&mut self, pose: &HmdMatrix34_t, width_m: f32, height_m: f32, bounds: [f32; 4], tex: (u32, u32),
        show: bool) -> Result<()> {
        if self.width_m != Some(width_m) {
            self.overlay.set_width_meters(width_m)?;
            self.width_m = Some(width_m);
        }
        // Unverified: that the runtime takes the aspect from the part of the texture inside the bounds.
        let aspect = texel_aspect(width_m, height_m, (bounds[2] - bounds[0]) * tex.0 as f32,
            (bounds[3] - bounds[1]) * tex.1 as f32);
        if (aspect - self.aspect).abs() > 1e-3 {
            self.overlay.set_texel_aspect(aspect)?;
            self.aspect = aspect;
        }
        if self.bounds != Some(bounds) {
            self.overlay.set_texture_bounds(bounds[0], bounds[1], bounds[2], bounds[3])?;
            self.bounds = Some(bounds);
        }
        self.overlay.set_transform_absolute(Universe::Standing, *pose)?;
        self.set_visible(show && self.has_texture)
    }

    /// Curves the overlay like `curve_radius_m` of a `Screen` (None: flat). Calls OpenVR only when it changes.
    fn set_curve(&mut self, width_m: f32, radius_m: Option<f32>) -> Result<()> {
        let c = overlay_curvature(width_m, radius_m);
        if (c - self.curvature).abs() > 1e-4 {
            // Unverified: that SteamVR keeps the middle of a curved overlay at the overlay's transform (our
            // pointer and cursor geometry in `screenpane-input` assume it).
            self.overlay.set_curvature(c)?;
            self.curvature = c;
        }
        Ok(())
    }

    fn set_visible(&mut self, show: bool) -> Result<()> {
        if show != self.visible {
            if show { self.overlay.show()? } else { self.overlay.hide()? }
            self.visible = show;
        }
        Ok(())
    }
}

/// A UI panel's image and overlay.
struct UiState {
    image: OverlayImage,
    /// Number of images drawn (0 = none yet).
    drawn: u64,
    panel: Option<Panel>,
}

/// A cursor shape from the Mac, as a static image.
struct Shape {
    image: OverlayImage,
    hotspot: (u32, u32),
}

/// The image of one canvas column (one Mac display).
struct ColumnImage {
    image: OverlayImage,
    /// Where the column is in the canvas: x, y, width, height (the image's size).
    rect: (u32, u32, u32, u32),
    /// The number of the last picture drawn into it, from `Xr::pictures` (0 = none yet).
    drawn: u64,
}

/// The canvas: one image per column, and the canvas size (for the screens' texture coordinates).
struct Canvas {
    columns: Vec<ColumnImage>,
    size: (u32, u32),
}

impl Canvas {
    fn drawn(&self) -> bool {
        self.columns.iter().any(|c| c.drawn > 0)
    }

    /// The column that screen `p` shows (the one with the middle of its texture range), and the texture bounds
    /// inside that column's image.
    fn column_of(&self, p: &Screen) -> Option<(&ColumnImage, [f32; 4])> {
        let (cw, ch) = (self.size.0 as f32, self.size.1 as f32);
        let mid = (p.u_range.0 + p.u_range.1) / 2.0 * cw;
        let c = self.columns.iter().find(|c| mid >= c.rect.0 as f32 && mid < (c.rect.0 + c.rect.2) as f32)?;
        let (x, y, w, h) = (c.rect.0 as f32, c.rect.1 as f32, c.rect.2 as f32, c.rect.3 as f32);
        Some((c, texture_bounds(((p.u_range.0 * cw - x) / w, (p.u_range.1 * cw - x) / w),
            ((p.v_range.0 * ch - y) / h, (p.v_range.1 * ch - y) / h))))
    }
}

pub struct Xr {
    // Drop order (fields drop top to bottom): overlays, then OpenVR (the last `Rc<Runtime>`), then the Vulkan
    // objects, then the device.
    pub(crate) screens: Vec<Panel>,
    /// The dashboard tab (`extras`); None until `create_dashboard` worked.
    pub(crate) dash: Option<crate::extras::Dashboard>,
    /// The screens are hidden (`set_hidden`): no overlay shown, no picture drawn, no controller input.
    pub(crate) hidden: bool,
    /// Counts the SteamVR keyboards shown; it is the keyboard's user value (`extras`).
    pub(crate) keyboard_gen: u64,
    ui_state: [Option<UiState>; 3],
    cursor: Option<Panel>,
    /// What the cursor overlay shows: None = nothing set yet, Some(None) = the dot, Some(Some(id)) = a shape.
    cursor_key: Option<Option<u32>>,
    pub(crate) rt: Rc<Runtime>,
    canvas: Option<Canvas>,
    dot: Option<OverlayImage>,
    shapes: HashMap<u32, Shape>,
    /// The ids in `shapes`, oldest first.
    shape_order: VecDeque<u32>,
    /// Number of canvas pictures drawn so far. It never goes back, also when the canvas image is made again, so a
    /// picture number is never used twice.
    pictures: u64,
    /// None if the input setup failed (no controllers).
    input: Option<Input>,
    /// The SteamVR dashboard is open.
    dashboard: bool,
    /// Each hand's ray is on a ScreenPane panel (this frame).
    on_ui: [bool; 2],
    /// Each hand's action set had the high priority in the last update.
    high: [bool; 2],
    pub(crate) mover: LayoutMover,
    pub(crate) dev: VulkanDevice,
    /// The app's origin in the standing universe; None until the first valid head pose (or after a reset).
    pub(crate) origin: Option<HmdMatrix34_t>,
    exiting: bool,
    last_frame: Option<Instant>,
}

impl Xr {
    pub fn new(app_name: &str) -> Result<Self> {
        let rt = Rc::new(Runtime::start().context("starting OpenVR (is SteamVR running?)")?);
        let dev = make_vulkan(&rt)?;
        let mover = LayoutMover::new(&dev.vk)?;
        info!("{app_name}: SteamVR overlay on {}", dev.device_name);
        let input = match Input::new(&rt) {
            Ok(i) => Some(i),
            Err(e) => {
                warn!("controller input setup failed, going on with no controllers: {e:#}");
                None
            }
        };
        Ok(Self { dash: None, hidden: false, keyboard_gen: 0, pictures: 0, input, dashboard: false, on_ui: [false; 2], high: [false; 2], screens: Vec::new(), ui_state: [None, None, None], cursor: None, cursor_key: None, rt,
            canvas: None, dot: None, shapes: HashMap::new(), shape_order: VecDeque::new(), mover, dev, origin: None, exiting: false,
            last_frame: None })
    }

    pub fn vk(&self) -> &VkContext {
        &self.dev.vk
    }

    /// The biggest image the device takes (width, height); the canvas must fit in it.
    pub fn max_swapchain(&self) -> (u32, u32) {
        let m = self.dev.max_image_dimension.min(MAX_SIDE);
        (m, m)
    }

    /// False while the SteamVR dashboard is open (the controllers belong to it), else true.
    pub fn focused(&self) -> bool {
        !self.dashboard
    }

    /// Handles runtime events. Call once per loop.
    pub fn poll(&mut self) -> Result<Status> {
        self.refresh_dashboard();
        while let Some(event) = self.rt.poll_event()? {
            if event == sys::EVREventType_VREvent_Quit {
                info!("SteamVR asks to quit");
                self.rt.acknowledge_quit()?;
                return Ok(Status::Exit);
            }
            if event == sys::EVREventType_VREvent_SeatedZeroPoseReset
                || event == sys::EVREventType_VREvent_StandingZeroPoseReset
            {
                debug!("zero pose reset: the app origin is taken again");
                self.origin = None;
            }
        }
        Ok(if self.exiting { Status::Exit } else { Status::Running })
    }

    fn refresh_dashboard(&mut self) {
        match self.rt.is_dashboard_visible() {
            Ok(v) => {
                if v != self.dashboard {
                    info!("SteamVR dashboard {}", if v { "open" } else { "closed" });
                }
                self.dashboard = v;
            }
            Err(e) => debug!("dashboard state: {e:#}"),
        }
    }

    /// Makes `poll` return `Exit`.
    pub fn request_exit(&mut self) -> Result<()> {
        self.exiting = true;
        Ok(())
    }

    /// Makes sure there is one image per canvas column, for these column rectangles (x, y, width, height) of a
    /// canvas of `size`.
    pub fn ensure_columns(&mut self, size: (u32, u32), rects: &[(u32, u32, u32, u32)]) -> Result<()> {
        if self.canvas.as_ref().is_some_and(|c| c.size == size
            && c.columns.iter().map(|c| c.rect).eq(rects.iter().copied()))
        {
            return Ok(());
        }
        self.canvas = None;
        let mut columns = Vec::new();
        for &rect in rects {
            let image = OverlayImage::new(&self.dev.vk, rect.2, rect.3)?;
            info!("screen image {}x{} {:?}", rect.2, rect.3, OverlayImage::FORMAT);
            columns.push(ColumnImage { image, rect, drawn: 0 });
        }
        self.canvas = Some(Canvas { columns, size });
        Ok(())
    }

    /// Makes the menu image (once); see `ensure_panel`.
    pub fn ensure_menu(&mut self, width: u32, height: u32) -> Result<(Vec<vk::Image>, vk::Format, bool)> {
        self.ensure_panel(UiPanel::Menu, width, height)
    }

    /// Draws the menu image; see `draw_panel`.
    pub fn draw_menu(&mut self, draw: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
        self.draw_panel(UiPanel::Menu, draw)
    }

    /// Makes a UI panel's image (once). Returns its images (one), its format and whether it is an sRGB format
    /// (false: UNORM, egui writes the final bytes), for `screenpane_render::menu::MenuRenderer`. The renderer
    /// starts from UNDEFINED and leaves the image in COLOR_ATTACHMENT_OPTIMAL; `draw_panel` moves it on.
    pub fn ensure_panel(&mut self, panel: UiPanel, width: u32, height: u32)
        -> Result<(Vec<vk::Image>, vk::Format, bool)> {
        let slot = &mut self.ui_state[panel as usize];
        if slot.is_none() {
            let image = OverlayImage::new(&self.dev.vk, width, height)
                .with_context(|| format!("creating the {panel:?} image"))?;
            info!("{} image {width}x{height} {:?}", format!("{panel:?}").to_lowercase(), OverlayImage::FORMAT);
            *slot = Some(UiState { image, drawn: 0, panel: None });
        }
        let s = slot.as_ref().context("UI image")?;
        Ok((vec![s.image.image], OverlayImage::FORMAT, false))
    }

    /// Draws the UI panel's image: `draw` gets the image index (0) and must submit its GPU work before it returns.
    pub fn draw_panel(&mut self, panel: UiPanel, draw: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
        let s = self.ui_state[panel as usize].as_mut().with_context(|| format!("no {panel:?} image (ensure_panel)"))?;
        draw(0)?;
        // SteamVR wants TRANSFER_SRC_OPTIMAL at submit. This also waits for the draw.
        self.mover.move_image(s.image.image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL)?;
        s.drawn += 1;
        Ok(())
    }

    /// Keeps the Mac's cursor shape `id` (straight-alpha RGBA, `width` x `height`, hotspot in pixels) for
    /// `CursorDraw::shape`. Shapes are cached by id; at most `MAX_CURSOR_SHAPES` are kept, and the oldest goes
    /// first. The Mac sends a shape once and later only its id, so a shape we drop cannot be drawn again until the
    /// Mac sends a new one: keep many (a long session used more than 70, seen 2026-12-10).
    pub fn set_cursor_shape(&mut self, id: u32, width: u32, height: u32, hotspot: (u32, u32), rgba: &[u8])
        -> Result<()> {
        if width == 0 || height == 0 || rgba.len() != (width * height * 4) as usize {
            bail!("cursor shape {width}x{height} with {} bytes", rgba.len());
        }
        if !self.shapes.contains_key(&id) {
            while self.shapes.len() >= MAX_CURSOR_SHAPES {
                let Some(old) = self.shape_order.pop_front() else { break };
                self.shapes.remove(&old);
                if self.cursor_key == Some(Some(old)) {
                    self.cursor_key = None;
                }
            }
            self.shape_order.push_back(id);
        }
        let image = self.static_image(width, height, rgba)?;
        self.shapes.insert(id, Shape { image, hotspot });
        if self.cursor_key == Some(Some(id)) {
            self.cursor_key = None; // the picture for this id changed
        }
        Ok(())
    }

    /// The cursor shape `id` is known (it was given to `set_cursor_shape`).
    pub fn has_cursor_shape(&self, id: u32) -> bool {
        self.shapes.contains_key(&id)
    }

    /// Makes a static image with the given RGBA pixels, ready for SteamVR (TRANSFER_SRC_OPTIMAL).
    pub(crate) fn static_image(&self, width: u32, height: u32, rgba: &[u8]) -> Result<OverlayImage> {
        let image = OverlayImage::new(&self.dev.vk, width, height)?;
        // The upload leaves COLOR_ATTACHMENT_OPTIMAL.
        screenpane_render::upload_rgba_once(&self.dev.vk, image.image, width, height, rgba)?;
        self.mover.move_image(image.image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL)?;
        Ok(image)
    }

    /// The app space to tracking space (standing universe), as a matrix. Before the first head pose it is the
    /// tracking origin.
    fn origin_or_identity(&self) -> HmdMatrix34_t {
        self.origin.unwrap_or(IDENTITY)
    }

    /// A pose in tracking space (standing universe) as a pose in the app space. For the controllers (step 3).
    pub fn to_local(&self, m: &HmdMatrix34_t) -> Ray {
        local_from(&self.origin_or_identity(), m)
    }

    /// The headset is worn: someone interacts with it. Unknown counts as worn (unverified what the Frame reports).
    fn worn(&self) -> bool {
        match self.rt.activity_level(0) {
            Ok(l) => l != sys::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle
                && l != sys::EDeviceActivityLevel_k_EDeviceActivityLevel_Standby
                && l != sys::EDeviceActivityLevel_k_EDeviceActivityLevel_Idle_Timeout,
            Err(e) => {
                debug!("activity level: {e:#}");
                true
            }
        }
    }

    /// One frame. If `draw` is given and the headset is worn (or `input.force`), the column images (one per
    /// canvas column, from `ensure_columns`) are passed to it. `draw` must submit its GPU work, leave every image
    /// it wrote in TRANSFER_SRC_OPTIMAL (in that submit: no CPU wait), and return which images changed. The
    /// overlays are updated and shown once an image was drawn.
    pub fn frame(&mut self, input: &FrameInput, draw: Option<&mut dyn FnMut(&[vk::Image]) -> Result<Vec<bool>>>)
        -> Result<FrameInfo> {
        let started = Instant::now();
        // A timeout is not an error.
        if !self.rt.wait_frame_sync(SYNC_TIMEOUT_MS)? {
            debug!("overlay frame sync: timeout");
        }
        let mut times = FrameTimes { sync_ms: started.elapsed().as_secs_f32() * 1000.0, ..Default::default() };
        let should_render = self.worn();
        if (!should_render || self.hidden) && !input.force && started.elapsed() < Duration::from_millis(5) {
            // The sync may return at once while the headset is off: do not spin.
            std::thread::sleep(Duration::from_millis(10));
        }
        let now = Instant::now();
        let dt = self.last_frame.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.last_frame = Some(now);
        let mut info = FrameInfo { should_render, dt, ..Default::default() };

        match self.rt.hmd_pose(Universe::Standing) {
            Ok(Some(pose)) => {
                let origin = *self.origin.get_or_insert_with(|| origin_from_head(&pose));
                info.head = Some(ray_from_mat(&mat_mul(&rigid_inverse(&origin), &pose)));
            }
            Ok(None) => {}
            Err(e) => debug!("head pose: {e:#}"),
        }

        let (may_draw, show) = frame_plan(self.hidden, should_render, input.force);
        if may_draw
            && let (Some(c), Some(draw)) = (self.canvas.as_mut(), draw)
        {
            let t = Instant::now();
            let images: Vec<vk::Image> = c.columns.iter().map(|c| c.image.image).collect();
            let changed = draw(&images)?;
            self.pictures += 1;
            for (col, _) in c.columns.iter_mut().zip(&changed).filter(|(_, ch)| **ch) {
                col.drawn = self.pictures;
            }
            info.drew = changed.iter().any(|&c| c);
            times.draw_ms = t.elapsed().as_secs_f32() * 1000.0;
        }

        let t = Instant::now();
        self.read_controllers(input, &mut info);

        let Some(origin) = self.origin else {
            info.times = times;
            return Ok(info); // no head pose yet: nothing is placed
        };
        let (tex_ms, textures) = self.update_screens(input, &origin, show)?;
        self.update_ui(input, &origin, show)?;
        if let Err(e) = self.update_cursor(input, &origin, show) {
            warn!("cursor: {e:#}");
        }
        times.texture_ms = tex_ms;
        times.textures = textures;
        times.place_ms = t.elapsed().as_secs_f32() * 1000.0 - tex_ms;
        info.times = times;
        Ok(info)
    }

    /// Reads the controllers and decides the action set priority of the next frame (Part 2: a game keeps its
    /// input when the ray is not on ScreenPane).
    fn read_controllers(&mut self, input: &FrameInput, info: &mut FrameInfo) {
        self.refresh_dashboard();
        if self.hidden {
            // Hidden screens: the controllers belong to the game. Priority 0 for both hands, `hands` stay default.
            self.on_ui = [false; 2];
            self.high = [false; 2];
            if let Some(inp) = self.input.as_mut() {
                let _ = inp.update([false; 2]);
            }
            return;
        }
        if self.dashboard {
            self.on_ui = [false; 2];
            self.high = [false; 2];
            return; // the dashboard has the controllers: `hands` stay default
        }
        let origin = self.origin_or_identity();
        let Some(inp) = self.input.as_mut() else { return };
        // An error is logged once by `update`; the state is then the old one or the default.
        let _ = inp.update(self.high);
        for i in 0..2 {
            let mut hand = inp.read(i, &|m| local_from(&origin, m));
            self.on_ui[i] = hand.ray.is_some_and(|r| {
                input.panels.iter().chain(input.menu.iter()).chain(input.stats.iter()).chain(input.keyboard.iter())
                    .any(|p| p.hit_local(&r).is_some())
            });
            // While a game runs, its own use of these buttons must not open our menu or keyboard: the ray must be
            // on ScreenPane.
            if (hand.menu || hand.keyboard) && !self.on_ui[i] && self.rt.scene_app_running().unwrap_or(false) {
                (hand.menu, hand.keyboard) = (false, false);
            }
            info.hands[i] = hand;
            self.high[i] = choose_high(self.on_ui[i], self.high[i], is_holding(&hand));
        }
    }

    /// Places the screens. Returns the time in `SetOverlayTexture` (ms) and the number of calls.
    fn update_screens(&mut self, input: &FrameInput, origin: &HmdMatrix34_t, show: bool) -> Result<(f32, u32)> {
        let rt = &self.rt;
        let canvas = self.canvas.as_ref().filter(|c| c.drawn());
        let (mut tex_ms, mut textures) = (0.0, 0);
        while self.screens.len() < input.panels.len() {
            let i = self.screens.len();
            self.screens.push(Panel::new(rt, &format!("screenpane.screen{i}"), &format!("ScreenPane screen {i}"),
                SORT_SCREEN, false)?);
        }
        for (i, panel) in self.screens.iter_mut().enumerate() {
            let Some((p, (col, bounds))) = input.panels.get(i)
                .and_then(|p| canvas.and_then(|c| c.column_of(p)).map(|cb| (p, cb)))
                .filter(|(_, (col, _))| col.drawn > 0)
            else {
                panel.set_visible(false)?; // an extra overlay, or nothing drawn yet
                continue;
            };
            let img = &col.image;
            // A new image for this overlay: its column changed, or the overlay showed another column before.
            if panel.serial != col.drawn || panel.image != Some(img.image) {
                let t = Instant::now();
                panel.set_texture(&self.dev.vk, img, col.drawn)?;
                tex_ms += t.elapsed().as_secs_f32() * 1000.0;
                textures += 1;
            }
            let pose = mat_mul(origin, &mat_from_pose(yaw_quat(p.yaw), p.center));
            panel.set_curve(p.width_m, p.radius())?;
            panel.update(&pose, p.width_m, p.height_m, bounds, (img.width, img.height), show)?;
        }
        Ok((tex_ms, textures))
    }

    fn update_ui(&mut self, input: &FrameInput, origin: &HmdMatrix34_t, show: bool) -> Result<()> {
        let places = [(UiPanel::Menu, &input.menu, SORT_MENU), (UiPanel::Stats, &input.stats, SORT_STATS),
            (UiPanel::Keyboard, &input.keyboard, SORT_KEYBOARD)];
        for (kind, place, sort) in places {
            let Some(s) = self.ui_state[kind as usize].as_mut() else { continue };
            let Some(p) = place.as_ref().filter(|_| s.drawn > 0) else {
                if let Some(panel) = s.panel.as_mut() {
                    panel.set_visible(false)?;
                }
                continue;
            };
            if s.panel.is_none() {
                let name = format!("{kind:?}");
                s.panel = Some(Panel::new(&self.rt, &format!("screenpane.{}", name.to_lowercase()),
                    &format!("ScreenPane {name}"), sort, true)?);
            }
            let Some(panel) = s.panel.as_mut() else { continue };
            if panel.serial != s.drawn {
                panel.set_texture(&self.dev.vk, &s.image, s.drawn)?;
            }
            let q = p.orientation();
            let pose = mat_mul(origin, &mat_from_pose(q, p.center));
            panel.update(&pose, p.width_m, p.height_m, [0.0, 0.0, 1.0, 1.0], (s.image.width, s.image.height), show)?;
        }
        Ok(())
    }

    fn update_cursor(&mut self, input: &FrameInput, origin: &HmdMatrix34_t, show: bool) -> Result<()> {
        let have_picture = self.canvas.as_ref().is_some_and(Canvas::drawn);
        let Some(c) = input.cursor.filter(|_| have_picture) else {
            if let Some(p) = self.cursor.as_mut() {
                p.set_visible(false)?;
            }
            return Ok(());
        };
        if self.dot.is_none() {
            self.dot = Some(self.static_image(CURSOR_PX, CURSOR_PX, &screenpane_render::cursor_dot(CURSOR_PX))?);
        }
        if self.cursor.is_none() {
            // Straight alpha is the overlay default.
            self.cursor = Some(Panel::new(&self.rt, "screenpane.cursor", "ScreenPane cursor", SORT_CURSOR, false)?);
        }
        // The Mac's shape with its hotspot on the pointer, or the dot centred on it.
        let shape = c.shape.and_then(|(id, m)| self.shapes.get(&id).map(|s| (id, s, m)));
        let (key, image, size, offset) = match shape {
            Some((id, s, m)) => {
                let (w, h) = (s.image.width as f32, s.image.height as f32);
                (Some(id), &s.image, (w * m, h * m), ((w / 2.0 - s.hotspot.0 as f32) * m, (s.hotspot.1 as f32 - h / 2.0) * m))
            }
            None => (None, self.dot.as_ref().context("cursor dot")?, (input.cursor_m, input.cursor_m), (0.0, 0.0)),
        };
        let panel = self.cursor.as_mut().context("cursor overlay")?;
        if self.cursor_key != Some(key) {
            panel.set_texture(&self.dev.vk, image, 0)?;
            self.cursor_key = Some(key);
        }
        let o = screenpane_input::rotate_y(Vec3 { x: offset.0, y: offset.1, z: 0.0 }, c.yaw);
        let at = Vec3 { x: c.at.x + o.x, y: c.at.y + o.y, z: c.at.z + o.z };
        let pose = mat_mul(origin, &mat_from_pose(yaw_quat(c.yaw), at));
        panel.update(&pose, size.0, size.1, [0.0, 0.0, 1.0, 1.0], (image.width, image.height), show)
    }
}

impl Drop for Xr {
    fn drop(&mut self) {
        // The overlays go first (field order), then OpenVR, then the images and the device.
        unsafe {
            let _ = self.dev.vk.device.device_wait_idle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn origin_is_level_and_keeps_head_position_and_yaw() {
        // A head at (1, 1.7, 2), turned 90 degrees left, and tilted: pitch must be dropped.
        let tilt = mat_from_pose(Quat { x: (0.3f32 / 2.0).sin(), y: 0.0, z: 0.0, w: (0.3f32 / 2.0).cos() },
            Vec3 { x: 0.0, y: 0.0, z: 0.0 });
        let turn = mat_from_pose(yaw_quat(std::f32::consts::FRAC_PI_2), Vec3 { x: 1.0, y: 1.7, z: 2.0 });
        let o = origin_from_head(&mat_mul(&turn, &tilt));
        assert!(close(o.m[0][3], 1.0) && close(o.m[1][3], 1.7) && close(o.m[2][3], 2.0));
        assert!(close(o.m[1][1], 1.0) && close(o.m[0][1], 0.0) && close(o.m[2][1], 0.0));
        assert!(close(o.m[0][2], 1.0), "yaw kept");
    }

    #[test]
    fn inverse_undoes_the_matrix() {
        let a = mat_from_pose(yaw_quat(0.7), Vec3 { x: 0.3, y: 1.2, z: -2.0 });
        let i = mat_mul(&rigid_inverse(&a), &a);
        for r in 0..3 {
            for c in 0..4 {
                assert!(close(i.m[r][c], IDENTITY.m[r][c]), "{r}{c}: {}", i.m[r][c]);
            }
        }
    }

    #[test]
    fn pose_and_matrix_round_trip() {
        let q = Quat { x: 0.1, y: 0.7, z: -0.2, w: 0.0 };
        let n = (q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w).sqrt();
        let q = Quat { x: q.x / n, y: q.y / n, z: q.z / n, w: q.w / n };
        let r = ray_from_mat(&mat_from_pose(q, Vec3 { x: 1.0, y: 2.0, z: 3.0 }));
        // q and -q are the same turn.
        let s = if r.orientation.x * q.x + r.orientation.y * q.y + r.orientation.z * q.z + r.orientation.w * q.w < 0.0 { -1.0 } else { 1.0 };
        assert!(close(s * r.orientation.x, q.x) && close(s * r.orientation.y, q.y));
        assert!(close(s * r.orientation.z, q.z) && close(s * r.orientation.w, q.w));
        assert!(close(r.position.z, 3.0));
    }

    #[test]
    fn curvature_follows_openvr_formula() {
        assert_eq!(overlay_curvature(1.8, None), 0.0);
        assert!(close(overlay_curvature(1.8, Some(1.5)), 1.8 / (2.0 * std::f32::consts::PI * 1.5)));
        assert!(close(overlay_curvature(2.0 * std::f32::consts::PI * 1.5, Some(1.5)), 1.0), "a closed cylinder");
    }

    #[test]
    fn hidden_screens_draw_and_show_nothing() {
        assert_eq!(frame_plan(false, true, false), (true, true));
        assert_eq!(frame_plan(false, false, false), (false, false));
        assert_eq!(frame_plan(false, false, true), (true, false));
        assert_eq!(frame_plan(true, true, false), (false, false));
        assert_eq!(frame_plan(true, true, true), (false, false));
    }

    #[test]
    fn bounds_and_aspect() {
        assert_eq!(texture_bounds((0.0, 0.5), (0.0, 1.0)), [0.0, 0.0, 0.5, 1.0]);
        // A 16:9 picture shown on a 1.6 x 0.9 m panel: square texels.
        assert!(close(texel_aspect(1.6, 0.9, 1920.0, 1080.0), 1.0));
        // The same picture on a 1.6 x 1.8 m panel: texels twice as tall as wide.
        assert!(close(texel_aspect(1.6, 1.8, 1920.0, 1080.0), 0.5));
    }
}
