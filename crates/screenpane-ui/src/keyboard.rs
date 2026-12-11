// SPDX-License-Identifier: AGPL-3.0-or-later
//! The keyboard panel: a Mac US (ANSI) keyboard that types into the Mac. It is its own XR panel (own swapchain),
//! aimed at with the controller ray like the menu. Every key gives `Action::MacKey` with the keysym a physical
//! keyboard sends. Shift, Control, Option and Command latch for the next key only; Caps Lock acts as Shift and stays
//! on until it is pressed again. Words for the keys the font cannot draw (arrows, command, delete).

use egui::{Color32, Pos2, Rect, RichText, Vec2};

use crate::{Action, KeyMods, MenuFrame};

/// The keys are 15 units (1u = one letter key) wide.
const COLS: f32 = 15.0;
/// Height of the title line above the keys, and of the Esc/F-key row, in units.
const HEADER: f32 = 0.55;
const ROW0: f32 = 0.7;
/// Space between keys, in units.
const GAP: f32 = 0.1;
/// The key units from the top of the keys to their bottom (the F-key row and five rows).
const ROWS_H: f32 = ROW0 + 5.0;

const XK_BACKSPACE: u32 = 0xff08;
const XK_TAB: u32 = 0xff09;
const XK_RETURN: u32 = 0xff0d;
const XK_ESCAPE: u32 = 0xff1b;
const XK_LEFT: u32 = 0xff51;
const XK_UP: u32 = 0xff52;
const XK_RIGHT: u32 = 0xff53;
const XK_DOWN: u32 = 0xff54;
const XK_F1: u32 = 0xffbe;
const XK_SPACE: u32 = 0x20;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// A character key, by its plain (unshifted) character.
    Char(char),
    /// A key with its own keysym (no shifted symbol).
    Sym(u32),
    Shift,
    Ctrl,
    Option,
    Cmd,
    Caps,
}

/// One key: its name (for tests), the word on it (None: from the character), and its place in units.
#[derive(Clone, Debug)]
struct Key {
    name: String,
    label: Option<&'static str>,
    kind: Kind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// The shifted symbol of a key on a US keyboard (letters in capitals).
fn shifted(c: char) -> char {
    match c {
        '`' => '~', '1' => '!', '2' => '@', '3' => '#', '4' => '$', '5' => '%', '6' => '^', '7' => '&', '8' => '*',
        '9' => '(', '0' => ')', '-' => '_', '=' => '+', '[' => '{', ']' => '}', '\\' => '|', ';' => ':', '\'' => '"',
        ',' => '<', '.' => '>', '/' => '?',
        c => c.to_ascii_uppercase(),
    }
}

/// The keysym of a character (as `screenpane-hid`'s `char_keysym`): Latin-1 as is, the rest in the Unicode range.
fn char_keysym(c: char) -> u32 {
    match c as u32 {
        cp @ (0x20..=0x7e | 0xa0..=0xff) => cp,
        cp => 0x0100_0000 | cp,
    }
}

/// What a physical US keyboard sends for the key `base` (its plain character) with `mods`: with Shift alone the
/// character the key makes (`A`, `@`) and Shift on; with Ctrl, Option or Cmd the plain key (`a`, `2`) and Shift as a
/// modifier (a shifted symbol with those is unverified).
fn char_key(base: char, mods: KeyMods) -> Action {
    let ch = if mods.shift && !mods.shortcut() { shifted(base) } else { base };
    Action::MacKey { keysym: char_keysym(ch), mods }
}

/// A key of the layout, in units.
fn cell(name: &str, label: Option<&'static str>, kind: Kind, (x, y, w, h): (f32, f32, f32, f32)) -> Key {
    Key { name: name.to_owned(), label, kind, x, y, w, h }
}

/// A row of 1u character keys from `x`.
fn chars(keys: &mut Vec<Key>, s: &str, x: f32, y: f32) {
    for (i, c) in s.chars().enumerate() {
        keys.push(cell(&c.to_string(), None, Kind::Char(c), (x + i as f32, y, 1.0, 1.0)));
    }
}

/// The keys, from the top row down, in units (15 wide).
fn layout() -> Vec<Key> {
    let mut keys = vec![cell("esc", Some("esc"), Kind::Sym(XK_ESCAPE), (0.0, 0.0, 1.5, ROW0))];
    // Row 0: Esc, F1 to F12.
    const F: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    for (i, name) in F.iter().enumerate() {
        keys.push(cell(name, Some(name), Kind::Sym(XK_F1 + i as u32), (1.5 + 1.125 * i as f32, 0.0, 1.125, ROW0)));
    }
    // The rows below: the plain keys, with the wide keys at the ends.
    let y = |row: u32| ROW0 + (row - 1) as f32;
    chars(&mut keys, "`1234567890-=", 0.0, y(1));
    keys.push(cell("delete", Some("delete"), Kind::Sym(XK_BACKSPACE), (13.0, y(1), 2.0, 1.0)));
    keys.push(cell("tab", Some("tab"), Kind::Sym(XK_TAB), (0.0, y(2), 1.5, 1.0)));
    chars(&mut keys, "qwertyuiop[]", 1.5, y(2));
    chars(&mut keys, "\\", 13.5, y(2));
    keys.push(cell("caps lock", Some("caps lock"), Kind::Caps, (0.0, y(3), 1.75, 1.0)));
    chars(&mut keys, "asdfghjkl;'", 1.75, y(3));
    keys.push(cell("return", Some("return"), Kind::Sym(XK_RETURN), (12.75, y(3), 2.25, 1.0)));
    keys.push(cell("shift", Some("shift"), Kind::Shift, (0.0, y(4), 2.25, 1.0)));
    chars(&mut keys, "zxcvbnm,./", 2.25, y(4));
    keys.push(cell("shift right", Some("shift"), Kind::Shift, (12.25, y(4), 2.75, 1.0)));
    // Row 5: modifiers, space, and the arrows as an inverted T (Up above Down, half height).
    let r5 = y(5);
    keys.extend([
        cell("control", Some("control"), Kind::Ctrl, (0.0, r5, 1.25, 1.0)),
        cell("option", Some("option"), Kind::Option, (1.25, r5, 1.25, 1.0)),
        cell("cmd", Some("cmd"), Kind::Cmd, (2.5, r5, 1.25, 1.0)),
        cell("space", Some(""), Kind::Sym(XK_SPACE), (3.75, r5, 5.75, 1.0)),
        cell("cmd right", Some("cmd"), Kind::Cmd, (9.5, r5, 1.25, 1.0)),
        cell("option right", Some("option"), Kind::Option, (10.75, r5, 1.25, 1.0)),
        cell("left", Some("left"), Kind::Sym(XK_LEFT), (12.0, r5 + 0.5, 1.0, 0.5)),
        cell("up", Some("up"), Kind::Sym(XK_UP), (13.0, r5, 1.0, 0.5)),
        cell("down", Some("down"), Kind::Sym(XK_DOWN), (13.0, r5 + 0.5, 1.0, 0.5)),
        cell("right", Some("right"), Kind::Sym(XK_RIGHT), (14.0, r5 + 0.5, 1.0, 0.5)),
    ]);
    keys
}

/// The panel's egui context and the latches.
pub struct KeyboardView {
    ctx: egui::Context,
    size_px: (u32, u32),
    pixels_per_point: f32,
    time: f64,
    pointer: Option<Pos2>,
    pressed: bool,
    /// Shift, Control, Option and Command for the next key only.
    mods: KeyMods,
    /// Caps Lock: Shift for every character key until it is pressed again.
    caps: bool,
    keys: Vec<Key>,
    /// Where each key was in the last frame (points), by name, for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    rects: std::collections::HashMap<String, Rect>,
}

impl KeyboardView {
    pub fn new(size_px: (u32, u32), pixels_per_point: f32) -> Self {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        crate::set_visuals(&ctx);
        ctx.all_styles_mut(|s| {
            s.spacing.button_padding = Vec2::new(1.0, 1.0);
        });
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, mods: KeyMods::default(),
            caps: false, keys: layout(), rects: Default::default() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    /// One frame. `typing_to`: which Mac gets the keys ("Mac 2: studio"), None with one Mac. `pointer`: where the
    /// ray hits the panel as (u, v) in 0..1, or None; `pressed`: the trigger. Returns the actions: `MacKey`, and
    /// `MacKeyboard(false)` from the hide key.
    pub fn frame(&mut self, typing_to: Option<&str>, pointer: Option<(f32, f32)>, pressed: bool, dt: f32)
        -> (Vec<Action>, MenuFrame) {
        self.time += dt.max(0.0) as f64;
        let size = Vec2::new(self.size_px.0 as f32, self.size_px.1 as f32) / self.pixels_per_point;
        let pos = pointer.map(|(u, v)| Pos2::new(u * size.x, v * size.y));
        let events = crate::pointer_events(&mut self.pointer, &mut self.pressed, pos, pressed);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(self.time),
            predicted_dt: dt,
            events,
            ..Default::default()
        };
        // One key unit in points, from the width and the height; the keys are centred sideways.
        let pad = 8.0;
        let unit = ((size.x - 2.0 * pad) / COLS).min((size.y - 2.0 * pad) / (HEADER + ROWS_H));
        let origin = Pos2::new((size.x - COLS * unit) / 2.0, pad);
        let (keys, mods, caps, pressed_now) = (&self.keys, &mut self.mods, &mut self.caps, self.pressed);
        let mut actions = Vec::new();
        let mut rects = std::collections::HashMap::new();
        let out = self.ctx.run_ui(input, |ui| {
            egui::Frame::central_panel(ui.style()).inner_margin(0.0).show(ui, |ui| {
                // Shift for the characters now: the one-shot latch or Caps Lock (not with Control, Option or
                // Command: Caps Lock is no part of a shortcut).
                let shown = KeyMods { shift: mods.shift || (*caps && !mods.shortcut()), ..*mods };
                // The title line: where the keys go, and the hide key.
                let head = Rect::from_min_size(origin, Vec2::new(COLS * unit, HEADER * unit));
                let typing = match typing_to {
                    Some(t) => format!("Typing on {t}"),
                    None => "Typing on the Mac".to_owned(),
                };
                ui.put(Rect::from_min_size(head.min, Vec2::new(head.width() - 2.2 * unit, head.height())),
                    egui::Label::new(RichText::new(typing).size(0.34 * unit).color(Color32::from_gray(170))));
                let hide = Rect::from_min_size(Pos2::new(head.max.x - 2.0 * unit, head.min.y),
                    Vec2::new(2.0 * unit, head.height() - GAP * unit));
                let r = ui.put(hide, egui::Button::new(RichText::new("hide").size(0.3 * unit)));
                rects.insert("hide".to_owned(), r.rect);
                if r.clicked() {
                    actions.push(Action::MacKeyboard(false));
                }
                let top = origin + Vec2::new(0.0, HEADER * unit);
                for k in keys {
                    let rect = Rect::from_min_size(top + Vec2::new(k.x, k.y) * unit + Vec2::splat(GAP * unit / 2.0),
                        Vec2::new(k.w - GAP, k.h - GAP) * unit);
                    let (text, size_u, on) = match k.kind {
                        Kind::Char(c) => (if shown.shift { shifted(c) } else { c.to_ascii_uppercase() }
                            .to_string(), 0.42, false),
                        Kind::Shift => (k.label.unwrap_or("").to_owned(), 0.27, mods.shift),
                        Kind::Ctrl => (k.label.unwrap_or("").to_owned(), 0.27, mods.ctrl),
                        Kind::Option => (k.label.unwrap_or("").to_owned(), 0.27, mods.option),
                        Kind::Cmd => (k.label.unwrap_or("").to_owned(), 0.27, mods.cmd),
                        Kind::Caps => (k.label.unwrap_or("").to_owned(), 0.27, *caps),
                        Kind::Sym(_) => (k.label.unwrap_or("").to_owned(), 0.27, false),
                    };
                    let b = egui::Button::new(RichText::new(text).size(size_u * unit)).selected(on);
                    let r = ui.put(rect, b);
                    rects.insert(k.name.clone(), r.rect);
                    if !r.clicked() {
                        continue;
                    }
                    // A key: the latches apply to it once (Caps Lock stays).
                    match k.kind {
                        Kind::Shift => mods.shift = !mods.shift,
                        Kind::Ctrl => mods.ctrl = !mods.ctrl,
                        Kind::Option => mods.option = !mods.option,
                        Kind::Cmd => mods.cmd = !mods.cmd,
                        Kind::Caps => *caps = !*caps,
                        Kind::Char(c) => {
                            actions.push(char_key(c, shown));
                            *mods = KeyMods::default();
                        }
                        Kind::Sym(keysym) => {
                            actions.push(Action::MacKey { keysym, mods: *mods });
                            *mods = KeyMods::default();
                        }
                    }
                }
            });
            if let Some(p) = pos {
                crate::pointer_dot(ui.ctx(), p, pressed_now);
            }
        });
        self.rects = rects;
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (actions, MenuFrame { primitives, textures_delta: out.textures_delta, pixels_per_point: out.pixels_per_point })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1120, 500);

    fn run(v: &mut KeyboardView, at: Option<(f32, f32)>, pressed: bool) -> Vec<Action> {
        let (a, out) = v.frame(Some("Mac 2: studio"), at, pressed, 0.016);
        out.discard();
        a
    }

    /// Clicks the key `name`: aim, press, release, then a frame to show the result. Returns the actions.
    fn click(v: &mut KeyboardView, name: &str) -> Vec<Action> {
        let r = *v.rects.get(name).unwrap_or_else(|| panic!("no key {name:?}"));
        let size = Vec2::new(v.size_px.0 as f32, v.size_px.1 as f32) / v.pixels_per_point;
        let uv = (r.center().x / size.x, r.center().y / size.y);
        run(v, Some(uv), false);
        run(v, Some(uv), true);
        let a = run(v, Some(uv), false);
        run(v, None, false);
        a
    }

    fn key(keysym: u32, mods: KeyMods) -> Action {
        Action::MacKey { keysym, mods }
    }

    fn view() -> KeyboardView {
        let mut v = KeyboardView::new(SIZE, 1.5);
        run(&mut v, None, false);
        v
    }

    const NONE: KeyMods = KeyMods { shift: false, ctrl: false, option: false, cmd: false };
    const SHIFT: KeyMods = KeyMods { shift: true, ..NONE };

    #[test]
    fn all_keys_fit_in_the_panel_and_do_not_overlap() {
        let v = view();
        let size = Vec2::new(SIZE.0 as f32, SIZE.1 as f32) / 1.5;
        assert_eq!(v.rects.len(), layout().len() + 1, "every key and hide");
        for (name, r) in &v.rects {
            assert!(r.min.x >= 0.0 && r.min.y >= 0.0 && r.max.x <= size.x && r.max.y <= size.y,
                "{name} fits in the panel: {r:?} of {size:?}");
            assert!(r.width() >= 20.0 && r.height() >= 15.0, "{name} is big enough to aim at: {r:?}");
        }
        let names: Vec<_> = v.rects.keys().collect();
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                assert!(!v.rects[*a].intersects(v.rects[*b]), "{a} and {b} overlap");
            }
        }
    }

    #[test]
    fn plain_keys_and_shift_give_keysyms() {
        let mut v = view();
        assert_eq!(click(&mut v, "a"), vec![key(0x61, NONE)]);
        assert_eq!(click(&mut v, "shift"), vec![]);
        assert_eq!(click(&mut v, "2"), vec![key(b'@' as u32, SHIFT)]);
        assert_eq!(click(&mut v, "2"), vec![key(b'2' as u32, NONE)], "Shift applies once");
        click(&mut v, "shift right");
        assert_eq!(click(&mut v, "a"), vec![key(0x41, SHIFT)]);
        for (base, sym) in [('`', '~'), ('-', '_'), ('=', '+'), ('[', '{'), (']', '}'), ('\\', '|'), (';', ':'),
            ('\'', '"'), (',', '<'), ('.', '>'), ('/', '?')] {
            click(&mut v, "shift");
            assert_eq!(click(&mut v, &base.to_string()), vec![key(sym as u32, SHIFT)], "{base}");
        }
    }

    #[test]
    fn caps_lock_stays_on_until_pressed_again() {
        let mut v = view();
        click(&mut v, "caps lock");
        assert_eq!(click(&mut v, "a"), vec![key(0x41, SHIFT)]);
        assert_eq!(click(&mut v, "b"), vec![key(0x42, SHIFT)], "still on");
        // With Cmd the letter stays plain and Caps Lock adds no Shift.
        click(&mut v, "cmd");
        assert_eq!(click(&mut v, "c"), vec![key(0x63, KeyMods { cmd: true, ..NONE })]);
        click(&mut v, "caps lock");
        assert_eq!(click(&mut v, "a"), vec![key(0x61, NONE)]);
    }

    #[test]
    fn modifiers_apply_to_the_next_key_only() {
        let mut v = view();
        let cmd = KeyMods { cmd: true, ..NONE };
        click(&mut v, "cmd");
        assert_eq!(click(&mut v, "c"), vec![key(0x63, cmd)]);
        assert_eq!(click(&mut v, "c"), vec![key(0x63, NONE)], "the latch cleared");
        click(&mut v, "control");
        click(&mut v, "option right");
        click(&mut v, "cmd right");
        assert_eq!(click(&mut v, "z"), vec![key(0x7a, KeyMods { ctrl: true, option: true, cmd: true, shift: false })]);
        // Cmd and Shift together: the plain key with both modifiers.
        click(&mut v, "cmd");
        click(&mut v, "shift");
        assert_eq!(click(&mut v, "a"), vec![key(0x61, KeyMods { shift: true, cmd: true, ..NONE })]);
        // A latch then a special key: Cmd + Tab.
        click(&mut v, "cmd");
        assert_eq!(click(&mut v, "tab"), vec![key(0xff09, cmd)]);
    }

    #[test]
    fn special_keys_give_their_keysyms() {
        let mut v = view();
        for (name, ks) in [("esc", 0xff1b), ("F1", 0xffbe), ("F5", 0xffc2), ("F12", 0xffc9), ("tab", 0xff09),
            ("delete", 0xff08), ("return", 0xff0d), ("space", 0x20), ("left", 0xff51), ("up", 0xff52),
            ("right", 0xff53), ("down", 0xff54)] {
            assert_eq!(click(&mut v, name), vec![key(ks, NONE)], "{name}");
        }
        // Caps Lock does not shift the special keys.
        click(&mut v, "caps lock");
        assert_eq!(click(&mut v, "return"), vec![key(0xff0d, NONE)]);
    }

    #[test]
    fn hide_key_hides_the_panel() {
        let mut v = view();
        assert_eq!(click(&mut v, "hide"), vec![Action::MacKeyboard(false)]);
    }

    #[test]
    fn arrows_are_an_inverted_t() {
        let v = view();
        let r = |n: &str| v.rects[n];
        assert!(r("left").center().x < r("down").center().x && r("down").center().x < r("right").center().x);
        assert!(r("up").center().y < r("down").center().y, "Up above Down");
        assert!((r("up").center().x - r("down").center().x).abs() < 0.5);
        assert!((r("left").center().y - r("down").center().y).abs() < 0.5);
        assert!(r("up").height() < r("a").height(), "half-height keys");
    }
}
