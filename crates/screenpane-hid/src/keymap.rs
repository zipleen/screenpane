// SPDX-License-Identifier: AGPL-3.0-or-later
//! Linux key codes (evdev) to X11 keysyms, which the Mac's RFB key handler expects. The rules are pippin's
//! (`vendor/pippin/src/ui/keymap.rs` and `ui/mod.rs`, for winit keys):
//! - modifiers by physical key, left and right apart: Super is Command, Alt is Option on the Mac;
//! - with Ctrl, Alt or Super held, the key's first-level symbol (Ctrl+C sends `c`, Option+2 sends `2` and the
//!   Mac's own layout makes the Option character);
//! - else the symbol the layout gives (Shift and Caps Lock applied), sent as its character: Latin-1 as is, other
//!   characters in the Unicode keysym range;
//! - a release sends the keysym that its press sent.

use std::collections::HashMap;

use anyhow::{Context, Result};
use xkbcommon::xkb;

/// The keyboard layout, as xkb RMLVO names (see `localectl list-x11-keymap-layouts`). Empty strings use xkb's
/// defaults (rules `evdev`, model `pc105`, layout `us`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardLayout {
    pub model: String,
    pub layout: String,
    pub variant: String,
    /// For example `"ctrl:nocaps"`.
    pub options: Option<String>,
}

/// Layouts offered in the menu: (label, xkb layout, xkb variant). `mac` variants are for Apple keyboards. Every
/// entry must compile in xkb (tested).
pub const LAYOUTS: [(&str, &str, &str); 16] = [
    ("US", "us", ""),
    ("US (Mac)", "us", "mac"),
    ("Portugal", "pt", ""),
    ("Portugal (Mac)", "pt", "mac"),
    ("UK", "gb", ""),
    ("UK (Mac)", "gb", "mac"),
    ("Germany", "de", ""),
    ("Germany (Mac)", "de", "mac"),
    ("France", "fr", ""),
    ("France (Mac)", "fr", "mac"),
    ("Spain", "es", ""),
    ("Latin America", "latam", ""),
    ("Italy", "it", ""),
    ("Italy (Mac)", "it", "mac"),
    ("Brazil", "br", ""),
    ("Switzerland", "ch", ""),
];

/// The index in `LAYOUTS` of a layout and variant (empty layout: xkb's default, `us`).
pub fn layout_index(layout: &str, variant: &str) -> Option<usize> {
    let layout = if layout.is_empty() { "us" } else { layout };
    LAYOUTS.iter().position(|&(_, l, v)| l == layout && v == variant)
}

// Linux input event codes (linux/input-event-codes.h).
pub const KEY_ESC: u16 = 1;
const KEY_LEFTCTRL: u16 = 29;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT: u16 = 56;
const KEY_CAPSLOCK: u16 = 58;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_LEFTMETA: u16 = 125;
const KEY_RIGHTMETA: u16 = 126;

pub const XK_RETURN: u32 = 0xff0d;
const XK_KP_ENTER: u32 = 0xff8d;

/// Keysym of a modifier key, by physical key (the host tells left and right apart).
fn modifier_keysym(code: u16) -> Option<u32> {
    Some(match code {
        KEY_LEFTSHIFT => 0xffe1,
        KEY_RIGHTSHIFT => 0xffe2,
        KEY_LEFTCTRL => 0xffe3,
        KEY_RIGHTCTRL => 0xffe4,
        KEY_CAPSLOCK => 0xffe5,
        KEY_LEFTALT => 0xffe9,
        KEY_RIGHTALT => 0xffea,
        KEY_LEFTMETA => 0xffeb,
        KEY_RIGHTMETA => 0xffec,
        _ => return None,
    })
}

/// Keysym for a typed character: Latin-1 maps directly, everything else uses the Unicode keysym range (as
/// pippin's `char_keysym`).
pub fn char_keysym(c: char) -> u32 {
    let cp = c as u32;
    match cp {
        0x20..=0x7e | 0xa0..=0xff => cp,
        _ => 0x0100_0000 | cp,
    }
}

/// Dead keys (accents that wait for the next key) are sent as the spacing accent. The Mac's own layout decides
/// what it types; whether macOS then combines it with the next key is unverified.
fn dead_key_char(raw: u32) -> Option<char> {
    Some(match raw {
        0xfe50 => '`',
        0xfe51 => '\u{b4}',
        0xfe52 => '^',
        0xfe53 => '~',
        0xfe57 => '\u{a8}',
        0xfe5b => '\u{b8}',
        _ => return None,
    })
}

/// The keysym to send for an xkb symbol, or None for no symbol.
fn rfb_keysym(sym: xkb::Keysym) -> Option<u32> {
    let raw = sym.raw();
    if raw == 0 {
        return None;
    }
    if raw == XK_KP_ENTER {
        return Some(XK_RETURN);
    }
    if let Some(c) = dead_key_char(raw) {
        return Some(char_keysym(c));
    }
    // Printable characters as the character; control keys (Return, Tab, BackSpace, Escape, Delete) keep their
    // keysym.
    match char::from_u32(xkb::keysym_to_utf32(sym)) {
        Some(c) if c >= ' ' && c != '\u{7f}' => Some(char_keysym(c)),
        _ => Some(raw),
    }
}

/// One keyboard's state: the xkb keymap and state, and what each held key sent.
pub struct KeyMapper {
    keymap: xkb::Keymap,
    state: xkb::State,
    /// Key code -> keysym sent at its press.
    pressed: HashMap<u16, u32>,
    /// Physical keys held now (also the ones that sent nothing).
    held: std::collections::HashSet<u16>,
}

impl KeyMapper {
    pub fn new(layout: &KeyboardLayout) -> Result<Self> {
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&ctx, "", &layout.model, &layout.layout, &layout.variant,
            layout.options.clone(), xkb::KEYMAP_COMPILE_NO_FLAGS)
            .with_context(|| format!("xkb cannot make keyboard layout {layout:?}"))?;
        let state = xkb::State::new(&keymap);
        Ok(Self { keymap, state, pressed: HashMap::new(), held: Default::default() })
    }

    /// Name of the compiled layout, for example "Portuguese (Macintosh)".
    pub fn layout_name(&self) -> String {
        self.keymap.layout_get_name(0).to_owned()
    }

    fn held_any(&self, codes: [u16; 2]) -> bool {
        codes.iter().any(|c| self.held.contains(c))
    }

    /// Ctrl, Alt (Option) and Super (Command) held, by physical key.
    pub fn shortcut_modifiers(&self) -> (bool, bool, bool) {
        (self.held_any([KEY_LEFTCTRL, KEY_RIGHTCTRL]), self.held_any([KEY_LEFTALT, KEY_RIGHTALT]),
            self.held_any([KEY_LEFTMETA, KEY_RIGHTMETA]))
    }

    /// An evdev key event (`value` 0 release, 1 press, 2 auto-repeat). Returns the key events for the Mac:
    /// (down, keysym), in order. A repeat sends the press again, as pippin does with winit's repeats.
    pub fn key(&mut self, code: u16, value: i32) -> Vec<(bool, u32)> {
        let kc = xkb::Keycode::new(code as u32 + 8);
        let mut out = Vec::new();
        match value {
            0 => {
                self.state.update_key(kc, xkb::KeyDirection::Up);
                self.held.remove(&code);
                if let Some(ks) = self.pressed.remove(&code) {
                    out.push((false, ks));
                }
            }
            1 | 2 => {
                if value == 1 {
                    self.state.update_key(kc, xkb::KeyDirection::Down);
                }
                let (ctrl, alt, sup) = self.shortcut_modifiers();
                let ks = match modifier_keysym(code) {
                    Some(m) => Some(m),
                    None if ctrl || alt || sup => {
                        let layout = self.state.key_get_layout(kc);
                        self.keymap.key_get_syms_by_level(kc, layout, 0).first().and_then(|&s| rfb_keysym(s))
                    }
                    None => rfb_keysym(self.state.key_get_one_sym(kc)),
                };
                self.held.insert(code);
                if let Some(ks) = ks {
                    if let Some(prev) = self.pressed.insert(code, ks)
                        && prev != ks
                    {
                        out.push((false, prev));
                    }
                    out.push((true, ks));
                }
            }
            _ => {}
        }
        out
    }

    /// Releases every key we hold on the Mac (when input stops going to the Mac, or the keyboard goes away).
    pub fn release_all(&mut self) -> Vec<(bool, u32)> {
        self.held.clear();
        self.pressed.drain().map(|(_, ks)| (false, ks)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Key codes used below (linux/input-event-codes.h).
    const KEY_2: u16 = 3;
    const KEY_A: u16 = 30;
    const KEY_C: u16 = 46;
    const KEY_ENTER: u16 = 28;
    const KEY_SEMICOLON: u16 = 39;
    const KEY_KPENTER: u16 = 96;

    fn us() -> KeyMapper {
        KeyMapper::new(&KeyboardLayout { layout: "us".into(), ..Default::default() }).unwrap()
    }

    fn tap(m: &mut KeyMapper, code: u16) -> Vec<(bool, u32)> {
        let mut v = m.key(code, 1);
        v.extend(m.key(code, 0));
        v
    }

    #[test]
    fn letters_shift_and_return() {
        let mut m = us();
        assert_eq!(tap(&mut m, KEY_A), vec![(true, 0x61), (false, 0x61)]);
        assert_eq!(m.key(KEY_LEFTSHIFT, 1), vec![(true, 0xffe1)]);
        assert_eq!(tap(&mut m, KEY_A), vec![(true, 0x41), (false, 0x41)]);
        assert_eq!(tap(&mut m, KEY_2), vec![(true, b'@' as u32), (false, b'@' as u32)]);
        assert_eq!(m.key(KEY_LEFTSHIFT, 0), vec![(false, 0xffe1)]);
        assert_eq!(tap(&mut m, KEY_ENTER), vec![(true, XK_RETURN), (false, XK_RETURN)]);
        assert_eq!(tap(&mut m, KEY_KPENTER), vec![(true, XK_RETURN), (false, XK_RETURN)]);
    }

    #[test]
    fn shortcut_sends_the_plain_key() {
        let mut m = us();
        assert_eq!(m.key(KEY_LEFTMETA, 1), vec![(true, 0xffeb)]); // Command
        assert_eq!(m.key(KEY_LEFTSHIFT, 1), vec![(true, 0xffe1)]);
        assert_eq!(tap(&mut m, KEY_C), vec![(true, 0x63), (false, 0x63)], "Cmd+Shift+C sends c");
        assert_eq!(m.shortcut_modifiers(), (false, false, true));
    }

    #[test]
    fn release_sends_what_the_press_sent() {
        let mut m = us();
        m.key(KEY_LEFTSHIFT, 1);
        assert_eq!(m.key(KEY_A, 1), vec![(true, 0x41)]);
        m.key(KEY_LEFTSHIFT, 0);
        assert_eq!(m.key(KEY_A, 0), vec![(false, 0x41)], "A, not a");
        // A repeat sends the press again.
        assert_eq!(m.key(KEY_A, 1), vec![(true, 0x61)]);
        assert_eq!(m.key(KEY_A, 2), vec![(true, 0x61)]);
        assert_eq!(m.release_all(), vec![(false, 0x61)]);
    }

    #[test]
    fn portuguese_mac_layout() {
        let mut m = KeyMapper::new(&KeyboardLayout { layout: "pt".into(), variant: "mac".into(),
            ..Default::default() }).unwrap();
        assert!(m.layout_name().contains("Portug"), "{}", m.layout_name());
        // The key right of L is c-cedilla on Portuguese layouts.
        assert_eq!(tap(&mut m, KEY_SEMICOLON), vec![(true, 0xe7), (false, 0xe7)]);
        // Option+2 sends 2 with Option held: the Mac's own layout makes the character.
        m.key(KEY_LEFTALT, 1);
        assert_eq!(tap(&mut m, KEY_2), vec![(true, b'2' as u32), (false, b'2' as u32)]);
    }

    #[test]
    fn unknown_layout_is_an_error() {
        assert!(KeyMapper::new(&KeyboardLayout { layout: "no-such-layout".into(), ..Default::default() }).is_err());
    }

    #[test]
    fn characters_outside_latin1_use_unicode_keysyms() {
        assert_eq!(char_keysym('a'), 0x61);
        assert_eq!(char_keysym('é'), 0xe9);
        assert_eq!(char_keysym('€'), 0x0100_20ac);
    }

    #[test]
    fn every_menu_layout_compiles() {
        for (label, layout, variant) in LAYOUTS {
            let m = KeyMapper::new(&KeyboardLayout { layout: layout.into(), variant: variant.into(), ..Default::default() });
            assert!(m.is_ok(), "{label}: {layout}({variant}) does not compile");
        }
        assert_eq!(layout_index("", ""), Some(0));
        assert_eq!(layout_index("pt", "mac"), Some(3));
        assert_eq!(layout_index("xx", ""), None);
    }
}
