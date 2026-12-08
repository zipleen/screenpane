// SPDX-License-Identifier: AGPL-3.0-or-later
//! Two Macs on one canvas (ADR 0011). Pure code: the canvas columns of all Macs, and the routing of pointer
//! events to the right Mac.

use std::collections::HashMap;

use screenpane_render::Column;

/// Where one Mac (feed) is on the shared canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MacSpan {
    /// Canvas x of the Mac's first column.
    pub x: u32,
    /// Width of all its columns. 0 = no pictures yet.
    pub width: u32,
    /// Height of its highest column.
    pub height: u32,
    /// Number of the Mac's first tile on the canvas.
    pub tile_base: usize,
    pub tiles: usize,
    pub columns: usize,
}

/// The canvas columns of all Macs, left to right, and where each Mac is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacLayout {
    pub columns: Vec<Column>,
    pub spans: Vec<MacSpan>,
}

/// `per_mac[i]` = the columns of Mac i (its displays, left to right). A Mac with no columns yet (no pictures)
/// gets a span of width 0 and 0 tiles at the x where it would start. None if no Mac has a column.
pub fn combine(per_mac: &[Vec<Column>]) -> Option<MacLayout> {
    let mut columns = Vec::new();
    let mut spans = Vec::with_capacity(per_mac.len());
    let (mut x, mut tile_base) = (0u32, 0usize);
    for cols in per_mac {
        let width: u32 = cols.iter().map(|c| c.width).sum();
        let tiles: usize = cols.iter().map(|c| c.tiles as usize).sum();
        let height = cols.iter().map(|c| c.height).max().unwrap_or(0);
        spans.push(MacSpan { x, width, height, tile_base, tiles, columns: cols.len() });
        columns.extend_from_slice(cols);
        x += width;
        tile_base += tiles;
    }
    if columns.is_empty() {
        return None;
    }
    Some(MacLayout { columns, spans })
}

/// The biggest display the Frame decodes well (pixels). At 5120x2880 the decoder is 100% busy (ADR 0011).
pub const CAP: (u32, u32) = (3840, 2160);

/// True if a display of this size (pixels) is above 4K.
pub fn over_cap(width: u32, height: u32) -> bool {
    width > CAP.0 || height > CAP.1 || u64::from(width) * u64::from(height) > u64::from(CAP.0) * u64::from(CAP.1)
}

/// The size to ask for when a Mac is above the cap: the same shape, scaled down to fit 3840x2160.
pub fn capped_size(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 || !over_cap(width, height) {
        return CAP;
    }
    let f = (f64::from(CAP.0) / f64::from(width)).min(f64::from(CAP.1) / f64::from(height));
    let even = |v: f64| (v.floor() as u32 & !1).max(2);
    (even(f64::from(width) * f).min(CAP.0), even(f64::from(height) * f).min(CAP.1))
}

/// What to do after a new display size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapStep {
    /// Nothing new.
    Nothing,
    /// Ask the Mac for this size (pixels). Once per time above the cap.
    Ask((u32, u32)),
    /// The display stays above the cap (asked and refused, or it cannot be asked): warn, once per mode.
    Warn(u32, u32),
}

/// Keeps a display within 4K: ask once, then warn. One per display of a Mac.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeCap {
    state: CapState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CapState {
    /// The last size was within the cap.
    #[default]
    Within,
    /// We asked for a smaller size and wait for the answer.
    Asked,
    /// Above the cap and no more asking; the size is the last one seen.
    Refused(u32, u32),
}

impl ModeCap {
    /// The Mac shows this size now (pixels). `can_ask`: the session can resize this display.
    pub fn size(&mut self, width: u32, height: u32, can_ask: bool) -> CapStep {
        if !over_cap(width, height) {
            self.state = CapState::Within;
            return CapStep::Nothing;
        }
        match self.state {
            CapState::Within if can_ask => {
                self.state = CapState::Asked;
                CapStep::Ask(capped_size(width, height))
            }
            CapState::Refused(w, h) if (w, h) == (width, height) => CapStep::Nothing,
            CapState::Within | CapState::Asked | CapState::Refused(..) => {
                self.state = CapState::Refused(width, height);
                CapStep::Warn(width, height)
            }
        }
    }

    /// The size to warn about now (above the cap, and no more asking).
    pub fn warning(&self) -> Option<(u32, u32)> {
        match self.state {
            CapState::Refused(w, h) => Some((w, h)),
            _ => None,
        }
    }
}

/// The menu's words for a display above the cap.
pub fn too_big_text(width: u32, height: u32) -> String {
    format!("{width}x{height} is too big for the Frame. Choose {}x{} or less in the Mac's Displays settings.",
        CAP.0, CAP.1)
}

/// The key events (down, keysym) of one complete press from the menu's Mac keyboard: the modifiers down, the key down
/// and up, the modifiers up in reverse order. The keysyms are the ones a physical keyboard sends
/// (`screenpane-hid`: left Shift, left Ctrl, left Alt = Option, left Super = Command).
pub fn key_presses(keysym: u32, mods: screenpane_ui::KeyMods) -> Vec<(bool, u32)> {
    let held: Vec<u32> = [(mods.shift, 0xffe1), (mods.ctrl, 0xffe3), (mods.option, 0xffe9), (mods.cmd, 0xffeb)]
        .into_iter().filter_map(|(on, ks)| on.then_some(ks)).collect();
    let mut out: Vec<(bool, u32)> = held.iter().map(|&ks| (true, ks)).collect();
    out.push((true, keysym));
    out.push((false, keysym));
    out.extend(held.iter().rev().map(|&ks| (false, ks)));
    out
}

/// Sends pointer events to the right Mac.
#[derive(Debug, Default)]
pub struct Router {
    focus: usize,
    held: Option<usize>,
}

impl Router {
    /// A canvas point to (Mac index, x, y on that Mac). The Mac is the span that contains x (spans with width 0
    /// never); x past the last span goes to the last non-empty span. While a button is held, events stay on the
    /// Mac where the button went down: x and y are clamped into that Mac's span. y is clamped to the Mac's
    /// height - 1. Updates focus to the returned Mac. None if no span has width > 0.
    pub fn route(&mut self, spans: &[MacSpan], buttons: u8, x: u16, y: u16) -> Option<(usize, u16, u16)> {
        let held = self.held.filter(|&m| spans.get(m).is_some_and(|s| s.width > 0));
        let mac = match held {
            Some(m) => m,
            None => {
                let x = u32::from(x);
                let last = spans.iter().rposition(|s| s.width > 0)?;
                spans.iter().position(|s| s.width > 0 && x >= s.x && x < s.x + s.width).unwrap_or(last)
            }
        };
        let s = &spans[mac];
        let lx = u32::from(x).saturating_sub(s.x).min(s.width - 1);
        let ly = u32::from(y).min(s.height.saturating_sub(1));
        self.held = (buttons != 0).then_some(mac);
        self.focus = mac;
        Some((mac, lx.min(u32::from(u16::MAX)) as u16, ly.min(u32::from(u16::MAX)) as u16))
    }

    /// The Mac that gets keys: the one of the last routed event (0 at first).
    pub fn focus(&self) -> usize {
        self.focus
    }

    /// Forget a held button (after a session restart).
    pub fn reset(&mut self) {
        self.held = None;
    }
}

/// The keys that are down, and the Mac each one went to. A key-up goes to the Mac of its key-down, even if the
/// focus moved in between: else that Mac keeps the key down.
#[derive(Debug, Default)]
pub struct HeldKeys {
    down: HashMap<u32, usize>,
}

impl HeldKeys {
    /// The Mac for a key event with `focus` as the current focus. A key-down of a key that is already down
    /// (key repeat) stays on its Mac. The key-up forgets the key.
    pub fn target(&mut self, down: bool, keysym: u32, focus: usize) -> usize {
        if down { *self.down.entry(keysym).or_insert(focus) } else { self.down.remove(&keysym).unwrap_or(focus) }
    }

    /// Forget the keys of one Mac (its session restarted: the Mac forgot them too).
    pub fn forget_mac(&mut self, mac: usize) {
        self.down.retain(|_, m| *m != mac);
    }

    /// Takes all held keys as (keysym, Mac), so their key-ups can be sent (the screens were hidden).
    pub fn take_all(&mut self) -> Vec<(u32, usize)> {
        self.down.drain().collect()
    }

    /// Forget all keys (no Macs).
    pub fn clear(&mut self) {
        self.down.clear();
    }
}

/// The id in the XR cursor cache for a Mac's cursor cache id: the feed number in the top 4 bits, so two Macs'
/// ids never clash. (Feeds 0..16.)
pub fn cursor_id(feed: usize, cache_id: u32) -> u32 {
    debug_assert!(feed < 16);
    ((feed as u32 & 0xF) << 28) | (cache_id & 0x0FFF_FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use screenpane_render::CanvasLayout;

    #[test]
    fn over_cap_limits() {
        assert!(!over_cap(3840, 2160));
        assert!(!over_cap(2384, 1456));
        assert!(over_cap(5120, 2880));
        assert!(over_cap(3841, 1000), "too wide");
        assert!(over_cap(1000, 2161), "too high");
        assert!(over_cap(3840, 2161));
        assert!(!over_cap(3000, 2160));
        assert!(!over_cap(0, 0));
    }

    #[test]
    fn capped_size_keeps_the_shape() {
        assert_eq!(capped_size(5120, 2880), (3840, 2160));
        assert_eq!(capped_size(5120, 2160), (3840, 1620));
        assert_eq!(capped_size(3000, 3000), (2160, 2160));
        assert!(!over_cap(capped_size(6016, 3384).0, capped_size(6016, 3384).1));
    }

    #[test]
    fn mode_cap_asks_once_then_warns() {
        let mut c = ModeCap::default();
        assert_eq!(c.size(2384, 1456, true), CapStep::Nothing);
        assert_eq!(c.size(5120, 2880, true), CapStep::Ask((3840, 2160)));
        assert_eq!(c.warning(), None, "waiting for the answer");
        assert_eq!(c.size(5120, 2880, true), CapStep::Warn(5120, 2880), "refused");
        assert_eq!(c.warning(), Some((5120, 2880)));
        assert_eq!(c.size(5120, 2880, true), CapStep::Nothing, "warn once per mode");
    }

    #[test]
    fn mode_cap_does_not_loop_with_other_sizes() {
        let mut c = ModeCap::default();
        assert!(matches!(c.size(5120, 2880, true), CapStep::Ask(_)));
        assert_eq!(c.size(4096, 2304, true), CapStep::Warn(4096, 2304), "other size after asking: refused");
        assert_eq!(c.size(5120, 2880, true), CapStep::Warn(5120, 2880), "new mode, new warning, no ask");
        assert_eq!(c.size(6016, 3384, true), CapStep::Warn(6016, 3384));
    }

    #[test]
    fn mode_cap_resets_in_the_cap() {
        let mut c = ModeCap::default();
        c.size(5120, 2880, true);
        c.size(5120, 2880, true);
        assert_eq!(c.size(3840, 2160, true), CapStep::Nothing);
        assert_eq!(c.warning(), None);
        assert_eq!(c.size(5120, 2880, true), CapStep::Ask((3840, 2160)), "above again: ask again");
        // Asked, then the answer is within the cap: reset too.
        assert_eq!(c.size(3840, 2160, true), CapStep::Nothing);
        assert!(matches!(c.size(5120, 2880, true), CapStep::Ask(_)));
    }

    #[test]
    fn mode_cap_warns_at_once_when_it_cannot_ask() {
        let mut c = ModeCap::default();
        assert_eq!(c.size(5120, 2880, false), CapStep::Warn(5120, 2880), "two displays: Apple's viewer never resizes");
        assert_eq!(c.warning(), Some((5120, 2880)));
        assert!(too_big_text(5120, 2880).starts_with("5120x2880 is too big"));
    }

    fn col(width: u32, tiles: u32, height: u32) -> Column {
        Column { width, tile_height: 544, tiles, height }
    }

    #[test]
    fn one_mac_one_column_is_identity() {
        let l = combine(&[vec![col(3840, 4, 2160)]]).unwrap();
        assert_eq!(l.spans.len(), 1);
        let mut r = Router::default();
        assert_eq!(r.route(&l.spans, 0, 100, 200), Some((0, 100, 200)));
        assert_eq!(r.route(&l.spans, 0, 3839, 2159), Some((0, 3839, 2159)));
        assert_eq!(r.route(&l.spans, 0, 5000, 3000), Some((0, 3839, 2159)));
    }

    #[test]
    fn two_macs_different_sizes() {
        let l = combine(&[vec![col(2384, 3, 1456)], vec![col(3840, 4, 2160)]]).unwrap();
        assert_eq!(l.spans[1].x, 2384);
        assert_eq!(l.spans[1].tile_base, 3);
        let mut r = Router::default();
        assert_eq!(r.route(&l.spans, 0, 2383, 1900), Some((0, 2383, 1455)));
        assert_eq!(r.route(&l.spans, 0, 2384, 1900), Some((1, 0, 1900)));
        assert_eq!(r.route(&l.spans, 0, 2400, 5), Some((1, 16, 5)));
        assert_eq!(r.route(&l.spans, 0, 9000, 5), Some((1, 3839, 5)));
    }

    #[test]
    fn mac_with_two_columns_then_one() {
        let l = combine(&[vec![col(1920, 4, 2160), col(1920, 4, 2160)], vec![col(2560, 3, 1440)]]).unwrap();
        let (a, b) = (l.spans[0], l.spans[1]);
        assert_eq!((a.x, a.width, a.height, a.tile_base, a.tiles, a.columns), (0, 3840, 2160, 0, 8, 2));
        assert_eq!((b.x, b.width, b.height, b.tile_base, b.tiles, b.columns), (3840, 2560, 1440, 8, 3, 1));
        let mut r = Router::default();
        assert_eq!(r.route(&l.spans, 0, 3000, 10), Some((0, 3000, 10)));
        assert_eq!(r.route(&l.spans, 0, 3840 + 7, 2000), Some((1, 7, 1439)));
    }

    #[test]
    fn mac_without_columns_is_skipped() {
        let l = combine(&[vec![col(1000, 2, 900)], vec![], vec![col(800, 1, 500)]]).unwrap();
        assert_eq!(l.spans[1], MacSpan { x: 1000, width: 0, height: 0, tile_base: 2, tiles: 0, columns: 0 });
        assert_eq!(l.spans[2].x, 1000);
        assert_eq!(l.spans[2].tile_base, 2);
        let mut r = Router::default();
        assert_eq!(r.route(&l.spans, 0, 1000, 0), Some((2, 0, 0)));
        assert_eq!(r.route(&l.spans, 0, 999, 0), Some((0, 999, 0)));
        // A trailing empty Mac: x past the end goes to the last non-empty Mac.
        let l = combine(&[vec![col(1000, 2, 900)], vec![]]).unwrap();
        assert_eq!(r.route(&l.spans, 0, 1500, 0), Some((0, 999, 0)));
        assert_eq!(combine(&[vec![], vec![]]), None);
        assert_eq!(combine(&[]), None);
        assert_eq!(Router::default().route(&[], 0, 0, 0), None);
    }

    #[test]
    fn drag_stays_on_first_mac_and_focus_follows() {
        let l = combine(&[vec![col(1000, 2, 900)], vec![col(800, 1, 500)]]).unwrap();
        let mut r = Router::default();
        assert_eq!(r.focus(), 0);
        assert_eq!(r.route(&l.spans, 0, 1100, 100), Some((1, 100, 100)));
        assert_eq!(r.focus(), 1);
        assert_eq!(r.route(&l.spans, 1, 990, 100), Some((0, 990, 100)));
        assert_eq!(r.focus(), 0);
        // Drag over Mac 2: stays on Mac 1, x clamped to its last pixel.
        assert_eq!(r.route(&l.spans, 1, 1200, 950), Some((0, 999, 899)));
        assert_eq!(r.focus(), 0);
        // The release goes to Mac 1 too.
        assert_eq!(r.route(&l.spans, 0, 1200, 50), Some((0, 999, 50)));
        // The next move goes to Mac 2.
        assert_eq!(r.route(&l.spans, 0, 1200, 50), Some((1, 200, 50)));
        assert_eq!(r.focus(), 1);
        // Drag from Mac 2 to the left: clamped to x = 0.
        assert_eq!(r.route(&l.spans, 1, 1010, 0), Some((1, 10, 0)));
        assert_eq!(r.route(&l.spans, 1, 100, 0), Some((1, 0, 0)));
        r.reset();
        assert_eq!(r.route(&l.spans, 1, 100, 0), Some((0, 100, 0)));
    }

    #[test]
    fn menu_keyboard_presses_are_complete() {
        use screenpane_ui::KeyMods;
        assert_eq!(key_presses(0x61, KeyMods::default()), vec![(true, 0x61), (false, 0x61)]);
        let mods = KeyMods { shift: true, ctrl: false, option: true, cmd: true };
        assert_eq!(key_presses(0x63, mods), vec![(true, 0xffe1), (true, 0xffe9), (true, 0xffeb), (true, 0x63),
            (false, 0x63), (false, 0xffeb), (false, 0xffe9), (false, 0xffe1)]);
    }

    #[test]
    fn key_up_goes_to_the_mac_of_the_key_down() {
        let mut k = HeldKeys::default();
        assert_eq!(k.target(true, 0x61, 0), 0);
        // Focus moved to Mac 1: the repeat and the release stay on Mac 0, a new key goes to Mac 1.
        assert_eq!(k.target(true, 0x61, 1), 0);
        assert_eq!(k.target(true, 0x62, 1), 1);
        assert_eq!(k.target(false, 0x61, 1), 0);
        assert_eq!(k.target(false, 0x62, 0), 1);
        // Released keys are forgotten: a stray key-up goes to the focus.
        assert_eq!(k.target(false, 0x61, 1), 1);
        assert_eq!(k.target(true, 0x61, 1), 1);
    }

    #[test]
    fn restart_forgets_keys_of_one_mac() {
        let mut k = HeldKeys::default();
        k.target(true, 1, 0);
        k.target(true, 2, 1);
        k.forget_mac(0);
        assert_eq!(k.target(false, 1, 1), 1); // forgotten: goes to the focus
        assert_eq!(k.target(false, 2, 0), 1); // kept
        k.target(true, 3, 0);
        k.clear();
        assert_eq!(k.target(false, 3, 1), 1);
    }

    #[test]
    fn take_all_gives_every_held_key_once() {
        let mut k = HeldKeys::default();
        k.target(true, 1, 0);
        k.target(true, 2, 1);
        let mut all = k.take_all();
        all.sort();
        assert_eq!(all, vec![(1, 0), (2, 1)]);
        assert!(k.take_all().is_empty());
    }

    #[test]
    fn cursor_ids() {
        assert_ne!(cursor_id(0, 5), cursor_id(1, 5));
        assert_eq!(cursor_id(0, 5), 5);
        assert_eq!(cursor_id(0, (1 << 28) - 1), (1 << 28) - 1);
        assert_eq!(cursor_id(1, 5) >> 28, 1);
        assert_eq!(cursor_id(15, 0) >> 28, 15);
    }

    #[test]
    fn combine_matches_canvas_layout() {
        let per_mac = vec![vec![col(1920, 4, 2160), col(1280, 3, 1440)], vec![col(2560, 3, 1440)]];
        let l = combine(&per_mac).unwrap();
        let flat: Vec<Column> = per_mac.concat();
        assert_eq!(l.columns, flat);
        let mut first = 0;
        for (cols, s) in per_mac.iter().zip(&l.spans) {
            // CanvasLayout holds two columns at most; check pairs through a sub-layout of the first columns.
            let all = CanvasLayout::new(&l.columns[..2]);
            if first < 2 {
                assert_eq!(all.unwrap().column_rect(first).unwrap().0, s.x);
            }
            first += cols.len();
        }
        let two = combine(&[vec![col(1920, 4, 2160)], vec![col(2560, 3, 1440)]]).unwrap();
        let c = CanvasLayout::new(&two.columns).unwrap();
        assert_eq!(c.column_rect(0).unwrap().0, two.spans[0].x);
        assert_eq!(c.column_rect(1).unwrap().0, two.spans[1].x);
        assert_eq!(c.canvas_width(), two.spans.iter().map(|s| s.width).sum::<u32>());
        assert_eq!(c.height(), 2160);
    }
}
