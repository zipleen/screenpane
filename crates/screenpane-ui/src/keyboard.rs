// SPDX-License-Identifier: AGPL-3.0-or-later
//! The keyboard panel: a full-size Mac US (ANSI) keyboard that types into the Mac. It is its own XR panel (own
//! swapchain), aimed at with the controller ray like the menu. Every key gives `Action::MacKey` with the keysym a
//! physical keyboard sends. Shift, Control, Option and Command latch for the next key only; Caps Lock acts as Shift
//! and stays on until it is pressed again. Words for the keys the font cannot draw (delete, return); the arrows are
//! drawn. The look follows the Steam Frame's keyboards (dark body, filled key caps).
//!
//! Around the main keys: a row of the Mac's own keys on top (Mission Control, App Windows, Show Desktop, Apps:
//! Apple's vendor keysyms, so the Mac's shortcut settings do not matter; Spotlight and the app switcher, which have
//! none), Cut, Copy, Paste, Undo and Redo on the left, and Insert, Home, Page Up, forward Delete, End, Page Down and
//! the arrows on the right.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::{Action, KeyMods, MenuFrame};

/// The main keys are 15 units (1u = one letter key) wide; the column on the left is `SIDE` wide and the group on
/// the right `NAV` wide, each `SPLIT` from the main keys.
const MAIN: f32 = 15.0;
const SIDE: f32 = 2.0;
const NAV: f32 = 3.0;
const SPLIT: f32 = 0.4;
/// Where the main keys and the group on the right start.
const MAIN_X: f32 = SIDE + SPLIT;
const NAV_X: f32 = MAIN_X + MAIN + SPLIT;
const COLS: f32 = NAV_X + NAV;
/// Height of the title line above the keys, of the Mac row and of the Esc/F-key row, in units; the space under the
/// Mac row.
const HEADER: f32 = 0.55;
const ROW_MAC: f32 = 0.7;
const MAC_GAP: f32 = 0.15;
const ROW0: f32 = 0.7;
/// Space between keys, in units.
const GAP: f32 = 0.1;
/// Top of the F-key row, and of the first of the five rows.
const F_Y: f32 = ROW_MAC + MAC_GAP;
const ROW1_Y: f32 = F_Y + ROW0;
/// The key units from the top of the keys to their bottom.
const ROWS_H: f32 = ROW1_Y + 5.0;

/// Apple's vendor keysyms, as Apple's Screen Sharing sends them (a key down only) and the Mac's Screen Sharing
/// agent takes them: it opens the view itself (read from the macOS 27 binaries: `ScreensharingAgent`'s
/// `HandleVendorKeysym` takes these four, `-[SSEventSession toggleServerMissionControl]` sends 0x1008FD02).
pub const VENDOR_APPS: u32 = 0x1008_fd00;
pub const VENDOR_SHOW_DESKTOP: u32 = 0x1008_fd01;
pub const VENDOR_MISSION_CONTROL: u32 = 0x1008_fd02;
pub const VENDOR_APP_WINDOWS: u32 = 0x1008_fd03;
/// Command, as `screenpane-hid` sends it (left Super).
const XK_CMD: u32 = 0xffeb;

/// Colours, in the style of the Steam Frame's keyboards: a dark navy body with round corners, filled keys with no
/// outline and a darker lower edge (a key cap), quieter special keys, and Steam's blue for a latched modifier.
const BODY: Color32 = Color32::from_rgb(15, 19, 27);
const BODY_EDGE: Color32 = Color32::from_rgb(44, 51, 64);
const KEY: Color32 = Color32::from_rgb(42, 49, 62);
const KEY_SPECIAL: Color32 = Color32::from_rgb(31, 37, 48);
const KEY_HOVER: Color32 = Color32::from_rgb(66, 76, 96);
const KEY_DOWN: Color32 = Color32::from_rgb(88, 100, 124);
const KEY_EDGE: Color32 = Color32::from_rgb(9, 12, 17);
const LATCHED: Color32 = Color32::from_rgb(22, 66, 116);
const LABEL: Color32 = Color32::from_rgb(232, 236, 242);
const LABEL_SOFT: Color32 = Color32::from_rgb(140, 148, 162);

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
const XK_HOME: u32 = 0xff50;
const XK_PAGE_UP: u32 = 0xff55;
const XK_PAGE_DOWN: u32 = 0xff56;
const XK_END: u32 = 0xff57;
/// Insert: the Mac takes it as Help.
const XK_INSERT: u32 = 0xff63;
const XK_DELETE: u32 = 0xffff;
const CMD: KeyMods = KeyMods { shift: false, ctrl: false, option: false, cmd: true };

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
    /// A shortcut with its own modifiers (Cut is Cmd+X), whatever is latched.
    Combo(u32, KeyMods),
    /// One of Apple's vendor keysyms (`VENDOR_*`).
    Vendor(u32),
    /// The app switcher: Command stays down, each press is a Tab (see `KeyboardView`).
    Switcher,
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

/// The keys, from the top row down, in units (`COLS` wide).
fn layout() -> Vec<Key> {
    // The Mac row, over the main keys.
    let mac: [(&str, &'static str, Kind); 6] = [
        ("mission control", "Mission Control", Kind::Vendor(VENDOR_MISSION_CONTROL)),
        ("app windows", "App Windows", Kind::Vendor(VENDOR_APP_WINDOWS)),
        ("show desktop", "Show Desktop", Kind::Vendor(VENDOR_SHOW_DESKTOP)),
        ("apps", "Apps", Kind::Vendor(VENDOR_APPS)),
        ("spotlight", "Spotlight", Kind::Combo(XK_SPACE, CMD)),
        ("app switcher", "App Switcher", Kind::Switcher),
    ];
    let w = MAIN / mac.len() as f32;
    let mut keys: Vec<Key> = mac.into_iter().enumerate()
        .map(|(i, (name, label, kind))| cell(name, Some(label), kind, (MAIN_X + w * i as f32, 0.0, w, ROW_MAC)))
        .collect();
    // Row 0: Esc, F1 to F12.
    keys.push(cell("esc", Some("Esc"), Kind::Sym(XK_ESCAPE), (MAIN_X, F_Y, 1.5, ROW0)));
    const F: [&str; 12] = ["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"];
    for (i, name) in F.iter().enumerate() {
        keys.push(cell(name, Some(name), Kind::Sym(XK_F1 + i as u32),
            (MAIN_X + 1.5 + 1.125 * i as f32, F_Y, 1.125, ROW0)));
    }
    // The rows below: the plain keys, with the wide keys at the ends.
    let y = |row: u32| ROW1_Y + (row - 1) as f32;
    let x = |u: f32| MAIN_X + u;
    chars(&mut keys, "`1234567890-=", x(0.0), y(1));
    keys.push(cell("delete", Some("Delete"), Kind::Sym(XK_BACKSPACE), (x(13.0), y(1), 2.0, 1.0)));
    keys.push(cell("tab", Some("Tab"), Kind::Sym(XK_TAB), (x(0.0), y(2), 1.5, 1.0)));
    chars(&mut keys, "qwertyuiop[]", x(1.5), y(2));
    chars(&mut keys, "\\", x(13.5), y(2));
    keys.push(cell("caps lock", Some("Caps Lock"), Kind::Caps, (x(0.0), y(3), 1.75, 1.0)));
    chars(&mut keys, "asdfghjkl;'", x(1.75), y(3));
    keys.push(cell("return", Some("Return"), Kind::Sym(XK_RETURN), (x(12.75), y(3), 2.25, 1.0)));
    keys.push(cell("shift", Some("Shift"), Kind::Shift, (x(0.0), y(4), 2.25, 1.0)));
    chars(&mut keys, "zxcvbnm,./", x(2.25), y(4));
    keys.push(cell("shift right", Some("Shift"), Kind::Shift, (x(12.25), y(4), 2.75, 1.0)));
    // Row 5: the modifiers and space.
    let mut at = 0.0;
    for (name, label, kind, w) in [
        ("control", "Control", Kind::Ctrl, 1.25),
        ("option", "Option", Kind::Option, 1.25),
        ("cmd", "\u{2318} Cmd", Kind::Cmd, 1.5),
        ("space", "", Kind::Sym(XK_SPACE), 7.0),
        ("cmd right", "\u{2318} Cmd", Kind::Cmd, 1.5),
        ("option right", "Option", Kind::Option, 1.25),
        ("control right", "Control", Kind::Ctrl, 1.25),
    ] {
        keys.push(cell(name, Some(label), kind, (x(at), y(5), w, 1.0)));
        at += w;
    }
    // The column on the left: Cut, Copy, Paste, Undo, Redo.
    for (i, (name, label, ch, mods)) in [
        ("cut", "Cut", 'x', CMD),
        ("copy", "Copy", 'c', CMD),
        ("paste", "Paste", 'v', CMD),
        ("undo", "Undo", 'z', CMD),
        ("redo", "Redo", 'z', KeyMods { shift: true, ..CMD }),
    ].into_iter().enumerate() {
        keys.push(cell(name, Some(label), Kind::Combo(char_keysym(ch), mods), (0.0, y(1 + i as u32), SIDE, 1.0)));
    }
    // The group on the right: Insert, Home, Page Up; forward Delete, End, Page Down; the arrows as an inverted T.
    for (name, label, ks, col, row) in [
        ("insert", "Insert", XK_INSERT, 0, 1),
        ("home", "Home", XK_HOME, 1, 1),
        ("page up", "Page\nUp", XK_PAGE_UP, 2, 1),
        ("forward delete", "Del", XK_DELETE, 0, 2),
        ("end", "End", XK_END, 1, 2),
        ("page down", "Page\nDown", XK_PAGE_DOWN, 2, 2),
        ("up", "up", XK_UP, 1, 4),
        ("left", "left", XK_LEFT, 0, 5),
        ("down", "down", XK_DOWN, 1, 5),
        ("right", "right", XK_RIGHT, 2, 5),
    ] {
        keys.push(cell(name, Some(label), Kind::Sym(ks), (NAV_X + col as f32, y(row), 1.0, 1.0)));
    }
    keys
}

/// One key cap at `rect`: a darker lower edge, and the face above it (lighter under the ray, lighter again while
/// pressed, blue with a blue edge while latched). Its rect is kept under `name`. True when clicked.
fn key_cap(ui: &mut egui::Ui, rects: &mut std::collections::HashMap<String, Rect>, name: &str, rect: Rect, unit: f32,
    latched: bool, special: bool) -> bool {
    let resp = ui.interact(rect, egui::Id::new(("key", name)), Sense::click());
    rects.insert(name.to_owned(), rect);
    let r = CornerRadius::same((0.14 * unit).round().clamp(2.0, 255.0) as u8);
    let edge = 0.07 * unit;
    let face = if resp.is_pointer_button_down_on() {
        KEY_DOWN
    } else if resp.hovered() {
        KEY_HOVER
    } else if latched {
        LATCHED
    } else if special {
        KEY_SPECIAL
    } else {
        KEY
    };
    let p = ui.painter();
    p.rect_filled(rect, r, KEY_EDGE);
    let face_rect = Rect::from_min_max(rect.min, rect.max - Vec2::new(0.0, edge));
    p.rect_filled(face_rect, r, face);
    if latched {
        p.rect_stroke(face_rect, r, Stroke::new(2.0, crate::ACCENT), egui::StrokeKind::Inside);
    }
    resp.clicked()
}

/// The label of key `k` on its cap: a letter (capital with Shift), the plain and the shifted symbol of a symbol key
/// (the one Shift gives is the bright one), a drawn arrow, or a word.
fn key_label(p: &egui::Painter, k: &Key, rect: Rect, unit: f32, shift: bool) {
    let face = Rect::from_min_max(rect.min, rect.max - Vec2::new(0.0, 0.07 * unit));
    let c = face.center();
    match k.kind {
        Kind::Char(ch) if ch.is_ascii_alphabetic() => {
            let t = if shift { ch.to_ascii_uppercase() } else { ch };
            p.text(c, Align2::CENTER_CENTER, t, FontId::proportional(0.42 * unit), LABEL);
        }
        Kind::Char(ch) => {
            let (big, small) = if shift { (LABEL, LABEL_SOFT) } else { (LABEL_SOFT, LABEL) };
            p.text(c - Vec2::new(0.0, 0.2 * unit), Align2::CENTER_CENTER, shifted(ch),
                FontId::proportional(0.27 * unit), big);
            p.text(c + Vec2::new(0.0, 0.14 * unit), Align2::CENTER_CENTER, ch, FontId::proportional(0.36 * unit),
                small);
        }
        Kind::Sym(ks @ (XK_LEFT | XK_UP | XK_RIGHT | XK_DOWN)) => {
            // The font has no arrows: a drawn one.
            let l = 0.26 * unit;
            let v = match ks {
                XK_LEFT => Vec2::new(-l, 0.0),
                XK_RIGHT => Vec2::new(l, 0.0),
                XK_UP => Vec2::new(0.0, -l),
                _ => Vec2::new(0.0, l),
            };
            p.arrow(c - v / 2.0, v, Stroke::new((0.05 * unit).max(1.5), LABEL));
        }
        _ => {
            let label = k.label.unwrap_or("");
            let size = if k.name.starts_with('F') && k.name.len() <= 3 {
                0.28
            } else if label.contains('\n') {
                0.21
            } else {
                0.25
            };
            p.text(c, Align2::CENTER_CENTER, label, FontId::proportional(size * unit), LABEL);
        }
    }
}

/// A key down and up as raw events, with Shift around it when `shift` (Command stays as it is).
fn tap(keysym: u32, shift: bool) -> Vec<Action> {
    const XK_SHIFT: u32 = 0xffe1;
    let ev = |down, keysym| Action::MacKeyEvent { down, keysym };
    let mut v = vec![ev(true, keysym), ev(false, keysym)];
    if shift {
        v.insert(0, ev(true, XK_SHIFT));
        v.push(ev(false, XK_SHIFT));
    }
    v
}

/// Command up if the app switcher is open, and it is closed.
fn release(switching: &mut bool) -> Vec<Action> {
    if std::mem::take(switching) { vec![Action::MacKeyEvent { down: false, keysym: XK_CMD }] } else { vec![] }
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
    /// The app switcher is open: Command is down on the Mac until a key chooses (Return, Space), cancels (Esc) or
    /// is any other key, or the panel goes away (`release`).
    switching: bool,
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
        Self { ctx, size_px, pixels_per_point, time: 0.0, pointer: None, pressed: false, mods: KeyMods::default(),
            caps: false, switching: false, keys: layout(), rects: Default::default() }
    }

    pub fn size_px(&self) -> (u32, u32) {
        self.size_px
    }

    /// Lets go of what the panel holds down on the Mac (Command of the app switcher). The app calls it when the
    /// panel is not shown, so no key stays down.
    pub fn release(&mut self) -> Vec<Action> {
        release(&mut self.switching)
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
        let (keys, mods, caps, switching, pressed_now) =
            (&self.keys, &mut self.mods, &mut self.caps, &mut self.switching, self.pressed);
        let mut actions = Vec::new();
        let mut rects = std::collections::HashMap::new();
        let out = self.ctx.run_ui(input, |ui| {
            // The body: round corners, the image's corners stay transparent.
            let body = Rect::from_min_size(Pos2::ZERO, size);
            ui.painter().rect(body.shrink(1.0), 0.32 * unit, BODY, Stroke::new(1.5, BODY_EDGE),
                egui::StrokeKind::Inside);
            // Shift for the characters now: the one-shot latch or Caps Lock (not with Control, Option or Command:
            // Caps Lock is no part of a shortcut).
            let shown = KeyMods { shift: mods.shift || (*caps && !mods.shortcut()), ..*mods };
            // The title line: where the keys go, and the hide key.
            let head = Rect::from_min_size(origin, Vec2::new(COLS * unit, HEADER * unit));
            let typing = match typing_to {
                Some(t) => format!("Typing on {t}"),
                None => "Typing on the Mac".to_owned(),
            };
            ui.painter().text(Pos2::new(head.min.x + 0.15 * unit, head.center().y - GAP * unit / 2.0),
                Align2::LEFT_CENTER, typing, FontId::proportional(0.32 * unit), LABEL_SOFT);
            let hide = Rect::from_min_size(Pos2::new(head.max.x - 1.0 * unit, head.min.y),
                Vec2::new(1.0 * unit - GAP * unit / 2.0, head.height() - GAP * unit));
            if key_cap(ui, &mut rects, "hide", hide, unit, false, true) {
                actions.extend(release(switching));
                actions.push(Action::MacKeyboard(false));
            }
            ui.painter().text(hide.center() - Vec2::new(0.0, 0.03 * unit), Align2::CENTER_CENTER, "\u{d7}",
                FontId::proportional(0.42 * unit), LABEL);
            let top = origin + Vec2::new(0.0, HEADER * unit);
            for k in keys {
                let rect = Rect::from_min_size(top + Vec2::new(k.x, k.y) * unit + Vec2::splat(GAP * unit / 2.0),
                    Vec2::new(k.w - GAP, k.h - GAP) * unit);
                let (special, on) = match k.kind {
                    Kind::Char(_) => (false, false),
                    Kind::Shift => (true, mods.shift),
                    Kind::Ctrl => (true, mods.ctrl),
                    Kind::Option => (true, mods.option),
                    Kind::Cmd => (true, mods.cmd),
                    Kind::Caps => (true, *caps),
                    Kind::Sym(XK_SPACE) => (false, false),
                    Kind::Sym(_) | Kind::Combo(..) | Kind::Vendor(_) => (true, false),
                    Kind::Switcher => (true, *switching),
                };
                let clicked = key_cap(ui, &mut rects, &k.name, rect, unit, on, special);
                key_label(ui.painter(), k, rect, unit, shown.shift);
                if !clicked {
                    continue;
                }
                // The app switcher is open (Command down): Tab and the arrows move in it, Return and Space choose,
                // Esc closes it. Any other key but Shift closes it (Command up), then does what it does.
                if *switching {
                    match k.kind {
                        Kind::Switcher => {
                            actions.extend(tap(XK_TAB, mods.shift));
                            *mods = KeyMods::default();
                            continue;
                        }
                        Kind::Sym(ks @ (XK_LEFT | XK_UP | XK_RIGHT | XK_DOWN)) => {
                            actions.extend(tap(ks, false));
                            continue;
                        }
                        Kind::Sym(XK_RETURN | XK_SPACE) => {
                            actions.extend(release(switching));
                            continue;
                        }
                        Kind::Sym(XK_ESCAPE) => {
                            actions.extend(tap(XK_ESCAPE, false));
                            actions.extend(release(switching));
                            continue;
                        }
                        // Shift latches as usual: Shift + the switcher key goes back.
                        Kind::Shift => {}
                        _ => actions.extend(release(switching)),
                    }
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
                    Kind::Combo(keysym, with) => {
                        actions.push(Action::MacKey { keysym, mods: with });
                        *mods = KeyMods::default();
                    }
                    Kind::Vendor(keysym) => {
                        actions.push(Action::MacKeyEvent { down: true, keysym });
                        *mods = KeyMods::default();
                    }
                    Kind::Switcher => {
                        actions.push(Action::MacKeyEvent { down: true, keysym: XK_CMD });
                        actions.extend(tap(XK_TAB, mods.shift));
                        *switching = true;
                        *mods = KeyMods::default();
                    }
                }
            }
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

    const SIZE: (u32, u32) = (1560, 540);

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
        assert!(r("home").center().x > r("delete").max.x, "the group on the right is right of the main keys");
        assert!(r("cut").max.x < r("tab").min.x, "the column on the left is left of the main keys");
    }

    fn ev(down: bool, keysym: u32) -> Action {
        Action::MacKeyEvent { down, keysym }
    }

    #[test]
    fn the_macs_own_keys_send_apples_vendor_keysyms_as_a_down_only() {
        let mut v = view();
        for (name, ks) in [("mission control", 0x1008_fd02), ("app windows", 0x1008_fd03),
            ("show desktop", 0x1008_fd01), ("apps", 0x1008_fd00)] {
            assert_eq!(click(&mut v, name), vec![ev(true, ks)], "{name}");
        }
        // A latch is used up by them, not added.
        click(&mut v, "cmd");
        assert_eq!(click(&mut v, "mission control"), vec![ev(true, 0x1008_fd02)]);
        assert_eq!(click(&mut v, "a"), vec![key(0x61, NONE)]);
    }

    #[test]
    fn shortcut_keys_and_the_keys_on_the_right() {
        let mut v = view();
        let cmd = KeyMods { cmd: true, ..NONE };
        for (name, ks, mods) in [("cut", 0x78, cmd), ("copy", 0x63, cmd), ("paste", 0x76, cmd), ("undo", 0x7a, cmd),
            ("redo", 0x7a, KeyMods { shift: true, ..cmd }), ("spotlight", 0x20, cmd), ("insert", 0xff63, NONE),
            ("home", 0xff50, NONE), ("end", 0xff57, NONE), ("page up", 0xff55, NONE), ("page down", 0xff56, NONE),
            ("forward delete", 0xffff, NONE)] {
            assert_eq!(click(&mut v, name), vec![key(ks, mods)], "{name}");
        }
        // A latch still applies to the keys on the right: Shift + End.
        click(&mut v, "shift");
        assert_eq!(click(&mut v, "end"), vec![key(0xff57, SHIFT)]);
    }

    #[test]
    fn the_app_switcher_holds_command_until_a_choice() {
        let mut v = view();
        let tab = [ev(true, 0xff09), ev(false, 0xff09)];
        let cmd_up = ev(false, 0xffeb);
        assert_eq!(click(&mut v, "app switcher"), [&[ev(true, 0xffeb)][..], &tab].concat());
        assert_eq!(click(&mut v, "app switcher"), tab.to_vec(), "Command stays down");
        assert_eq!(click(&mut v, "right"), vec![ev(true, 0xff53), ev(false, 0xff53)]);
        click(&mut v, "shift");
        assert_eq!(click(&mut v, "app switcher"),
            vec![ev(true, 0xffe1), ev(true, 0xff09), ev(false, 0xff09), ev(false, 0xffe1)], "Shift goes back");
        assert_eq!(click(&mut v, "return"), vec![cmd_up], "Return chooses: Command up only");
        assert_eq!(click(&mut v, "a"), vec![key(0x61, NONE)], "closed");
        // Esc closes it; any other key lets Command go first; so do hide and `release`.
        click(&mut v, "app switcher");
        assert_eq!(click(&mut v, "esc"), vec![ev(true, 0xff1b), ev(false, 0xff1b), cmd_up]);
        click(&mut v, "app switcher");
        assert_eq!(click(&mut v, "q"), vec![cmd_up, key(0x71, NONE)]);
        click(&mut v, "app switcher");
        assert_eq!(click(&mut v, "hide"), vec![cmd_up, Action::MacKeyboard(false)]);
        click(&mut v, "app switcher");
        assert_eq!(v.release(), vec![cmd_up]);
        assert_eq!(v.release(), vec![], "once");
    }
}
