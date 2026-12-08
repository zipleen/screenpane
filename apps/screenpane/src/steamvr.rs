// SPDX-License-Identifier: AGPL-3.0-or-later
//! The app's SteamVR code (ADR 0012): the dashboard tab, the text of the SteamVR keyboard, the curve value.

/// A curve value fit for the layout: 0..1, and 0 for a bad number.
pub fn curve(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// What hiding or showing the screens needs besides the overlays (step 6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HideEffects {
    /// Let go of held Mac keys and mouse buttons (the screens will not get their release).
    pub release_input: bool,
    /// Close the SteamVR keyboard.
    pub close_keyboard: bool,
    /// Ask the Macs for a keyframe: the pictures that came while hidden were not drawn.
    pub keyframe: bool,
}

/// What to do when the hidden state goes from `was` to `now`. Nothing if it did not change.
pub fn hide_effects(was: bool, now: bool) -> HideEffects {
    HideEffects { release_input: !was && now, close_keyboard: !was && now, keyframe: was && !now }
}

/// The dashboard page needs a new picture: only while our tab is the open one, and when it just opened, the label
/// changed, or the pointer is on it (or just left it, so egui sees it go).
pub fn should_draw_page(active: bool, was_active: bool, changed: bool, pointer_on: bool, was_pointer_on: bool) -> bool {
    active && (!was_active || changed || pointer_on || was_pointer_on)
}

/// The dashboard tab of ScreenPane in SteamVR (ADR 0012, step 6): its page and what the page asked for.
pub struct Tab {
    view: Option<(screenpane_ui::dashboard::DashboardView, screenpane_render::menu::MenuRenderer)>,
    was_active: bool,
    was_pointer: bool,
    hidden: bool,
}

pub use screenpane_ui::dashboard::DashAction;

const PAGE_PX: (u32, u32) = (1000, 600);

impl Tab {
    /// Makes the tab. If SteamVR refuses, it warns and the app goes on without the tab.
    pub fn new(xr: &mut screenpane_openvr::Xr) -> Self {
        let view = xr.create_dashboard(PAGE_PX).and_then(|(images, format, srgb)| {
            screenpane_render::menu::MenuRenderer::new(xr.vk(), format, srgb, PAGE_PX, &images)
        });
        let view = match view {
            Ok(r) => Some((screenpane_ui::dashboard::DashboardView::new(PAGE_PX, 1.5), r)),
            Err(e) => {
                tracing::warn!("dashboard tab: {e:#}; going on without it");
                None
            }
        };
        Self { view, was_active: false, was_pointer: false, hidden: false }
    }

    /// One loop turn: reads the page's mouse (always, to empty its queue), draws the page if needed, and returns
    /// what was clicked. `hidden` is the screens' state, for the button label.
    pub fn step(&mut self, xr: &mut screenpane_openvr::Xr, hidden: bool, dt: f32) -> Vec<DashAction> {
        let Some((view, renderer)) = self.view.as_mut() else { return Vec::new() };
        let p = xr.dashboard_pointer();
        let active = xr.dashboard_active();
        let (pointer_on, changed) = (p.at.is_some(), hidden != self.hidden);
        let draw = should_draw_page(active, self.was_active, changed, pointer_on, self.was_pointer);
        (self.was_active, self.was_pointer, self.hidden) = (active, pointer_on && active, hidden);
        if !draw {
            return Vec::new();
        }
        let (actions, mut f) = view.frame(hidden, p.at, p.pressed, dt);
        if let Err(e) = xr.draw_dashboard(&mut |i| renderer.draw(i, &f.primitives, &mut f.textures_delta,
            f.pixels_per_point))
        {
            tracing::warn!("dashboard tab: {e:#}");
        }
        f.discard();
        actions
    }
}

const XK_SHIFT_L: u32 = 0xffe1;
const XK_RETURN: u32 = 0xff0d;
const XK_BACKSPACE: u32 = 0xff08;
const XK_TAB: u32 = 0xff09;
const XK_ESCAPE: u32 = 0xff1b;

/// The keysym of a character (Latin-1 as its code, other Unicode as 0x01000000 + code point). Does not know
/// control characters.
fn char_keysym(c: char) -> u32 {
    match c as u32 {
        cp @ (0x20..=0x7e | 0xa0..=0xff) => cp,
        cp => 0x0100_0000 | cp,
    }
}

/// A character a US keyboard makes with Shift (the same as the on-screen keyboard: it sends the shifted
/// character, with Shift held).
fn needs_shift(c: char) -> bool {
    c.is_ascii_uppercase() || "~!@#$%^&*()_+{}|:\"<>?".contains(c)
}

/// The key events (down, keysym) for text from the SteamVR keyboard (minimal mode): each character is a press
/// (Shift held for capitals and shifted symbols). Newline is Return, backspace (8 or 127) is BackSpace, tab is
/// Tab, `ESC [ A/B/C/D` are Up, Down, Right, Left, a lone ESC is Escape. Other control characters and unknown
/// escape sequences give nothing.
pub fn text_to_keys(text: &str) -> Vec<(bool, u32)> {
    let mut out = Vec::new();
    let mut press = |shift: bool, keysym: u32| {
        if shift {
            out.push((true, XK_SHIFT_L));
        }
        out.push((true, keysym));
        out.push((false, keysym));
        if shift {
            out.push((false, XK_SHIFT_L));
        }
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' if chars.peek() == Some(&'[') => {
                chars.next();
                match chars.next() {
                    Some('A') => press(false, 0xff52),
                    Some('B') => press(false, 0xff54),
                    Some('C') => press(false, 0xff53),
                    Some('D') => press(false, 0xff51),
                    _ => {}
                }
            }
            '\x1b' => press(false, XK_ESCAPE),
            '\n' | '\r' => press(false, XK_RETURN),
            '\u{8}' | '\u{7f}' => press(false, XK_BACKSPACE),
            '\t' => press(false, XK_TAB),
            c if c.is_control() => {}
            c => press(needs_shift(c), char_keysym(c)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presses(text: &str) -> Vec<u32> {
        text_to_keys(text).into_iter().filter(|&(down, _)| down).map(|(_, k)| k).collect()
    }

    #[test]
    fn letters_symbols_and_unicode() {
        assert_eq!(text_to_keys("a"), vec![(true, 0x61), (false, 0x61)]);
        assert_eq!(text_to_keys("A"), vec![(true, 0xffe1), (true, 0x41), (false, 0x41), (false, 0xffe1)]);
        assert_eq!(presses("@2"), vec![0xffe1, 0x40, 0x32]);
        assert_eq!(presses("\u{e9}"), vec![0xe9]);
        assert_eq!(presses("\u{20ac}"), vec![0x0100_20ac]);
        assert_eq!(presses("\u{1f600}"), vec![0x0101_f600]);
    }

    #[test]
    fn special_keys() {
        assert_eq!(presses("\n"), vec![0xff0d]);
        assert_eq!(presses("\u{8}\u{7f}"), vec![0xff08, 0xff08]);
        assert_eq!(presses("\t"), vec![0xff09]);
        assert_eq!(presses("\u{1b}[A\u{1b}[B\u{1b}[C\u{1b}[D"), vec![0xff52, 0xff54, 0xff53, 0xff51]);
        assert_eq!(presses("\u{1b}"), vec![0xff1b]);
        assert_eq!(presses("\u{1b}[Zx"), vec![0x78], "unknown sequence is dropped");
        assert_eq!(presses("\u{1}"), Vec::<u32>::new());
    }

    #[test]
    fn hiding_releases_input_and_showing_asks_for_a_keyframe() {
        assert_eq!(hide_effects(false, true), HideEffects { release_input: true, close_keyboard: true, keyframe: false });
        assert_eq!(hide_effects(true, false), HideEffects { release_input: false, close_keyboard: false, keyframe: true });
        assert_eq!(hide_effects(true, true), HideEffects::default());
        assert_eq!(hide_effects(false, false), HideEffects::default());
    }

    #[test]
    fn page_is_drawn_only_when_open_and_needed() {
        assert!(!should_draw_page(false, true, true, true, true), "tab not open: never");
        assert!(should_draw_page(true, false, false, false, false), "just opened");
        assert!(should_draw_page(true, true, true, false, false), "label changed");
        assert!(should_draw_page(true, true, false, true, false), "pointer on it");
        assert!(should_draw_page(true, true, false, false, true), "pointer just left");
        assert!(!should_draw_page(true, true, false, false, false), "nothing new");
    }

    #[test]
    fn curve_is_clamped() {
        assert_eq!(curve(f32::NAN), 0.0);
        assert_eq!(curve(-1.0), 0.0);
        assert_eq!(curve(0.5), 0.5);
        assert_eq!(curve(3.0), 1.0);
    }
}
