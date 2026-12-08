// SPDX-License-Identifier: AGPL-3.0-or-later
//! The SteamVR keyboard and the dashboard tab (ADR 0012, steps 5 and 6).
//!
//! The keyboard is in "minimal" mode: each key comes at once as `VREvent_KeyboardCharInput` (UTF-8, or an ANSI
//! escape sequence for the arrow keys). Typed text is never logged here.

use std::ffi::c_char;

use anyhow::{Context, Result, anyhow};
use ash::vk;
use screenpane_input::Screen;
use tracing::{debug, info, warn};

use crate::runtime::{ColorSpace, Overlay, Universe, call};
use crate::sys;
use crate::vulkan::OverlayImage;
use crate::xr::{Xr, mat_from_pose, mat_mul};

/// The size of the thumbnail (the dashboard's tab icon), pixels.
const THUMB_PX: u32 = 128;
/// The width of the dashboard page in metres. Unverified: that SteamVR keeps this for a dashboard overlay.
const DASH_WIDTH_M: f32 = 1.6;

/// What the SteamVR keyboard tells us.
#[derive(Clone, PartialEq, Eq)]
pub enum KeyboardEvent {
    /// Text typed (one key: a character, or an escape sequence such as the arrow keys).
    Text(String),
    /// The keyboard is closed (the user hid it, or SteamVR did).
    Closed,
}

// The text must never reach a log, also not through `{:?}`.
impl std::fmt::Debug for KeyboardEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyboardEvent::Text(_) => f.write_str("Text(..)"),
            KeyboardEvent::Closed => f.write_str("Closed"),
        }
    }
}

/// The text of `VREvent_Keyboard_t::cNewInput`: up to 8 bytes of UTF-8, with or without a NUL at the end.
/// None if it is empty or not valid UTF-8.
pub fn char_input_text(bytes: &[u8; 8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    if end == 0 {
        return None;
    }
    std::str::from_utf8(&bytes[..end]).ok().map(str::to_owned)
}

/// True if a keyboard event is from an older keyboard than the one shown now. `user` is the event's user value
/// (the number we gave to `ShowKeyboardForOverlay`); 0 means the event does not say, and counts as current.
pub fn stale_keyboard_event(user: u64, current: u64) -> bool {
    user != 0 && user != current
}

/// What the dashboard page's mouse is doing: where it is on the page (0..1, top left is 0,0) and the left button.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DashPointer {
    pub at: Option<(f32, f32)>,
    pub pressed: bool,
}

/// A mouse event of the dashboard page, in the mouse scale (the page's pixels, Y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DashMouse {
    Move(f32, f32),
    Down(f32, f32),
    Up(f32, f32),
    /// The pointer left the page.
    Leave,
}

/// OpenVR's mouse Y starts at the bottom of the texture (`openvr.h`, `VREvent_Mouse_t`); ours starts at the top.
pub fn mouse_y_from_top(y: f32, height: f32) -> f32 {
    height - y
}

impl DashPointer {
    /// Takes one event. `size` is the mouse scale (the page's size in pixels).
    pub fn apply(&mut self, ev: DashMouse, size: (f32, f32)) {
        let uv = |x: f32, y: f32| ((x / size.0).clamp(0.0, 1.0), (mouse_y_from_top(y, size.1) / size.1).clamp(0.0, 1.0));
        match ev {
            DashMouse::Move(x, y) => self.at = Some(uv(x, y)),
            DashMouse::Down(x, y) => {
                self.at = Some(uv(x, y));
                self.pressed = true;
            }
            DashMouse::Up(x, y) => {
                self.at = Some(uv(x, y));
                self.pressed = false;
            }
            DashMouse::Leave => *self = Self::default(),
        }
    }
}

/// The tab icon: a dark square with a lighter screen in it, as RGBA bytes (all opaque).
pub fn thumbnail_rgba(size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let (lo, hi) = (size / 6, size - size / 6);
    for y in 0..size {
        for x in 0..size {
            let on_screen = x >= lo && x < hi && y >= lo + size / 12 && y < hi - size / 12;
            let rim = on_screen && (x < lo + 4 || x >= hi - 4 || y < lo + size / 12 + 4 || y >= hi - size / 12 - 4);
            let c: [u8; 3] = if rim { [96, 165, 250] } else if on_screen { [52, 58, 70] } else { [24, 26, 31] };
            out.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    out
}

/// The dashboard tab: the page overlay (main), its icon (thumbnail) and the page's image.
pub struct Dashboard {
    // Overlays first: they go before the images they show.
    main: Overlay,
    _thumb: Overlay,
    _thumb_image: OverlayImage,
    image: OverlayImage,
    size: (u32, u32),
    pointer: DashPointer,
}

impl Xr {
    /// Makes the dashboard tab (`CreateDashboardOverlay`): the page of `size` pixels with mouse input, and an icon.
    /// Returns what `screenpane_render::menu::MenuRenderer` needs for the page image (as `ensure_panel` does).
    /// On error the app goes on without the tab.
    pub fn create_dashboard(&mut self, size: (u32, u32)) -> Result<(Vec<vk::Image>, vk::Format, bool)> {
        let (mut main, mut thumb) = (0, 0);
        let e = call!(self.rt.overlay, CreateDashboardOverlay(c"screenpane.dashboard".as_ptr() as *mut c_char,
            c"ScreenPane".as_ptr() as *mut c_char, &mut main, &mut thumb));
        self.rt.check(e, "CreateDashboardOverlay")?;
        let (main, thumb) = (Overlay::from_handle(&self.rt, main), Overlay::from_handle(&self.rt, thumb));
        main.set_flag(sys::VROverlayFlags_IsPremultiplied, true)?;
        main.set_width_meters(DASH_WIDTH_M)?;
        let e = call!(self.rt.overlay, SetOverlayInputMethod(main.handle, sys::VROverlayInputMethod_Mouse));
        self.rt.check(e, "SetOverlayInputMethod")?;
        // Mouse events then come in the page's pixels (Y up).
        let mut scale = sys::HmdVector2_t { v: [size.0 as f32, size.1 as f32] };
        let e = call!(self.rt.overlay, SetOverlayMouseScale(main.handle, &mut scale));
        self.rt.check(e, "SetOverlayMouseScale")?;
        let thumb_image = self.static_image(THUMB_PX, THUMB_PX, &thumbnail_rgba(THUMB_PX))?;
        thumb.set_vulkan_texture(&self.dev.vk, thumb_image.image, THUMB_PX, THUMB_PX, OverlayImage::FORMAT,
            ColorSpace::Gamma)?;
        let image = OverlayImage::new(&self.dev.vk, size.0, size.1).context("creating the dashboard image")?;
        let target = (vec![image.image], OverlayImage::FORMAT, false);
        info!("dashboard tab {}x{}", size.0, size.1);
        self.dash = Some(Dashboard { main, _thumb: thumb, _thumb_image: thumb_image, image, size,
            pointer: DashPointer::default() });
        Ok(target)
    }

    /// The tab is the open page of the dashboard now (the dashboard is open and our tab is the active one).
    pub fn dashboard_active(&self) -> bool {
        let Some(d) = self.dash.as_ref() else { return false };
        (|| -> Result<bool> { Ok(call!(self.rt.overlay, IsActiveDashboardOverlay(d.main.handle))) })()
            .unwrap_or(false)
    }

    /// Reads the page's mouse events, up to the next button change (call it every turn, so the queue empties), and
    /// returns where the pointer is and if the left button is down. Default if there is no tab.
    pub fn dashboard_pointer(&mut self) -> DashPointer {
        let Some(d) = self.dash.as_mut() else { return DashPointer::default() };
        let size = (d.size.0 as f32, d.size.1 as f32);
        for _ in 0..256 {
            let mut ev = unsafe { std::mem::zeroed::<sys::VREvent_t>() };
            let got = (|| -> Result<bool> {
                Ok(call!(self.rt.overlay, PollNextOverlayEvent(d.main.handle, &mut ev,
                    std::mem::size_of::<sys::VREvent_t>() as u32)))
            })();
            match got {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    debug!("dashboard events: {e:#}");
                    break;
                }
            }
            let m = unsafe { ev.data.mouse };
            let left = m.button == sys::EVRMouseButton_VRMouseButton_Left;
            let mouse = match ev.eventType {
                t if t == sys::EVREventType_VREvent_MouseMove => DashMouse::Move(m.x, m.y),
                t if t == sys::EVREventType_VREvent_MouseButtonDown && left => DashMouse::Down(m.x, m.y),
                t if t == sys::EVREventType_VREvent_MouseButtonUp && left => DashMouse::Up(m.x, m.y),
                t if t == sys::EVREventType_VREvent_FocusLeave => DashMouse::Leave,
                _ => continue,
            };
            d.pointer.apply(mouse, size);
            // One button change per call: a press and release in the same turn must not be lost.
            if matches!(mouse, DashMouse::Down(..) | DashMouse::Up(..)) {
                break;
            }
        }
        d.pointer
    }

    /// Draws the page image: `draw` gets the image index (0) and must submit its GPU work before it returns. Then
    /// the picture goes to SteamVR (TRANSFER_SRC_OPTIMAL, as for the other panels).
    pub fn draw_dashboard(&mut self, draw: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
        let d = self.dash.as_ref().context("no dashboard tab")?;
        draw(0)?;
        self.mover.move_image(d.image.image, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL)?;
        d.main.set_vulkan_texture(&self.dev.vk, d.image.image, d.image.width, d.image.height, OverlayImage::FORMAT,
            ColorSpace::Gamma)
    }

    /// Hides or shows all ScreenPane screens and panels (the dashboard tab stays). While hidden: no overlay is
    /// shown, no Mac picture is drawn, and the controllers belong to the game (priority 0, `hands` default). The
    /// app keeps servicing the Mac streams. Not saved.
    pub fn set_hidden(&mut self, hidden: bool) {
        if hidden != self.hidden {
            info!("screens {}", if hidden { "hidden" } else { "shown" });
        }
        self.hidden = hidden;
    }

    /// Shows the SteamVR keyboard for the first screen overlay and puts it at `place` (a panel in the app's
    /// space, for example where our own keyboard panel would be). Minimal mode: no buffer, each key is an event.
    /// Needs a screen overlay, so call it after the first `frame`. "Already in use" is a warning, not an error.
    pub fn show_keyboard(&mut self, place: &Screen) -> Result<()> {
        let screen = self.screens.first().ok_or_else(|| anyhow!("SteamVR keyboard: no screen overlay yet"))?;
        // The user value says which keyboard an event is from (`stale_keyboard_event`). Never 0.
        let serial = self.keyboard_gen + 1;
        let flags = sys::EKeyboardFlags_KeyboardFlag_Minimal | sys::EKeyboardFlags_KeyboardFlag_ShowArrowKeys
            | sys::EKeyboardFlags_KeyboardFlag_HideDoneKey;
        let e = call!(self.rt.overlay, ShowKeyboardForOverlay(screen.overlay.handle,
            sys::EGamepadTextInputMode_k_EGamepadTextInputModeNormal,
            sys::EGamepadTextInputLineMode_k_EGamepadTextInputLineModeMultipleLines, flags,
            c"ScreenPane".as_ptr() as *mut c_char, 0, c"".as_ptr() as *mut c_char, serial));
        if e == sys::EVROverlayError_VROverlayError_KeyboardAlreadyInUse {
            warn!("SteamVR keyboard: already in use");
            return Ok(());
        }
        self.rt.check(e, "ShowKeyboardForOverlay")?;
        self.keyboard_gen = serial;
        // Unverified: that SteamVR takes this transform for a keyboard of an overlay, and in which pose
        // convention (we give the panel's pose in the standing universe, as for an overlay).
        let origin = self.origin.unwrap_or(crate::xr::IDENTITY);
        let mut m = mat_mul(&origin, &mat_from_pose(place.orientation(), place.center));
        call!(self.rt.overlay, SetKeyboardTransformAbsolute(Universe::Standing.raw(), &mut m));
        Ok(())
    }

    pub fn hide_keyboard(&mut self) {
        let r = (|| -> Result<()> {
            call!(self.rt.overlay, HideKeyboard());
            Ok(())
        })();
        if let Err(e) = r {
            debug!("SteamVR keyboard: {e:#}");
        }
    }

    /// The keyboard events since the last call. They come from the first screen overlay's own queue only (the
    /// character event is also in the global queue: it is not read there, or it would come twice). Other events of
    /// that queue are dropped.
    pub fn take_keyboard_events(&mut self) -> Vec<KeyboardEvent> {
        let mut out = Vec::new();
        let Some(screen) = self.screens.first() else { return out };
        let current = self.keyboard_gen;
        for _ in 0..256 {
            let mut ev = unsafe { std::mem::zeroed::<sys::VREvent_t>() };
            let got = match (|| -> Result<bool> {
                Ok(call!(self.rt.overlay, PollNextOverlayEvent(screen.overlay.handle, &mut ev,
                    std::mem::size_of::<sys::VREvent_t>() as u32)))
            })() {
                Ok(g) => g,
                Err(e) => {
                    debug!("SteamVR overlay events: {e:#}");
                    break;
                }
            };
            if !got {
                break;
            }
            // Events of an older keyboard (hidden and shown again at once) are dropped.
            let user = unsafe { ev.data.keyboard.uUserValue };
            if stale_keyboard_event(user, current) {
                debug!("SteamVR keyboard: event of an older keyboard dropped");
                continue;
            }
            match ev.eventType {
                t if t == sys::EVREventType_VREvent_KeyboardCharInput => {
                    let bytes: [u8; 8] = unsafe { ev.data.keyboard.cNewInput };
                    if let Some(text) = char_input_text(&bytes) {
                        out.push(KeyboardEvent::Text(text));
                    }
                }
                t if t == sys::EVREventType_VREvent_KeyboardClosed || t == sys::EVREventType_VREvent_KeyboardDone => {
                    out.push(KeyboardEvent::Closed);
                }
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_input_with_nul_or_full() {
        assert_eq!(char_input_text(b"a\0\0\0\0\0\0\0").as_deref(), Some("a"));
        assert_eq!(char_input_text(b"\x1b[D\0\0\0\0\0").as_deref(), Some("\x1b[D"));
        // Eight bytes, no NUL.
        assert_eq!(char_input_text(b"abcdefgh").as_deref(), Some("abcdefgh"));
        assert_eq!(char_input_text(&[0xc3, 0xa9, 0, 0, 0, 0, 0, 0]).as_deref(), Some("\u{e9}"));
    }

    #[test]
    fn empty_or_broken_input_is_none() {
        assert_eq!(char_input_text(&[0; 8]), None);
        assert_eq!(char_input_text(&[0xe2, 0x82, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn old_keyboard_events_are_stale() {
        assert!(stale_keyboard_event(1, 2), "closed event of the first keyboard, the second is shown");
        assert!(!stale_keyboard_event(2, 2));
        assert!(!stale_keyboard_event(0, 2), "no user value: counted as current");
    }

    #[test]
    fn mouse_y_starts_at_the_top() {
        assert_eq!(mouse_y_from_top(0.0, 600.0), 600.0);
        assert_eq!(mouse_y_from_top(600.0, 600.0), 0.0);
        let mut p = DashPointer::default();
        p.apply(DashMouse::Move(100.0, 600.0), (200.0, 600.0));
        assert_eq!(p.at, Some((0.5, 0.0)), "OpenVR y = height is the top edge");
        p.apply(DashMouse::Down(200.0, 0.0), (200.0, 600.0));
        assert_eq!((p.at, p.pressed), (Some((1.0, 1.0)), true));
        p.apply(DashMouse::Up(200.0, 0.0), (200.0, 600.0));
        assert!(!p.pressed);
        p.apply(DashMouse::Down(0.0, 0.0), (200.0, 600.0));
        p.apply(DashMouse::Leave, (200.0, 600.0));
        assert_eq!(p, DashPointer::default(), "leaving lets go of the button");
    }

    #[test]
    fn thumbnail_is_opaque_rgba() {
        let t = thumbnail_rgba(THUMB_PX);
        assert_eq!(t.len(), (THUMB_PX * THUMB_PX * 4) as usize);
        assert!(t.chunks(4).all(|p| p[3] == 255));
        assert_ne!(&t[..3], &t[(THUMB_PX as usize * 64 + 64) * 4..][..3], "the screen differs from the corner");
    }

    #[test]
    fn debug_does_not_show_text() {
        assert_eq!(format!("{:?}", KeyboardEvent::Text("secret".into())), "Text(..)");
    }
}
