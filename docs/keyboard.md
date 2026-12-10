# Keyboard handling

How a key gets from a keyboard to the Mac. Why: ADR 0005 (`decisions/0005-keyboard-mouse-evdev.md`).

## The path (physical keyboard)
1. `crates/screenpane-hid/src/lib.rs`: one thread reads USB and Bluetooth keyboards from `/dev/input/event*`
   (evdev). It grabs them (`EVIOCGRAB`) while input goes to the Mac. Ctrl + Alt + Super + Escape stops and starts
   this. It sends `HidEvent::Key { down, keysym }`.
2. `crates/screenpane-hid/src/keymap.rs` (`KeyMapper`): evdev key code to X11 keysym, with xkbcommon and the
   chosen layout. The rules are at the top of the file. In short:
   - Modifiers are sent by physical key (Super = Command, Alt = Option).
   - With Ctrl, Alt or Super held: the key's first-level symbol. The Mac's own layout makes the character.
   - Else: the character that the Frame-side layout gives, as a keysym (Latin-1 as is, other characters in the
     Unicode keysym range `0x0100_0000 | code point`).
   - A release sends the keysym that its press sent.
   - Dead keys: see below.
3. `apps/screenpane/src/xr.rs` (search `HidEvent::Key`): the key goes to the focused Mac
   (`held_keys.target`, so a key-up goes to the Mac that got its key-down), or to a text field (Connect page,
   Mic tab) through `screenpane_ui::text_key`.
4. `Session::key(down, keysym)` in `vendor/pippin/src/session/mod.rs`: an RFB key event to the Mac.

## Dead keys (accents)
The Mac's RFB key handler types a spacing accent at once. It does not wait for the next key (seen on the Mac
host, 2026-12-10, with `pt` `mac`: `´` then `e` typed `´e`). So `KeyMapper` composes dead keys itself
(`compose_key`, `compose`):
- A dead key sends nothing and waits.
- The next letter sends the composed character: `´` `e` gives `é`, `~` `a` gives `ã`, Shift is applied.
- Space sends the accent alone. The same dead key twice sends the accent once.
- BackSpace or Escape cancels the accent (sends nothing).
- Any other key sends the accent, then that key.
- Ctrl, Alt or Super with a key cancels the accent.
- The table covers grave, acute, circumflex, tilde, diaeresis and cedilla on Latin letters (Portuguese,
  Spanish, French, German and similar). Add rows to `compose` for more.

Composed characters also go to the text fields on the Frame, because they use the same keysyms.

## Layout
- Command line: `--keyboard-layout`, `--keyboard-variant`, `--keyboard-model`, `--keyboard-options` (xkb names).
- Menu: `LAYOUTS` in `keymap.rs`; `Action::Layout` in `xr.rs` calls `Hid::set_layout`.
- The Frame-side layout must match the physical keyboard. The Mac's input source matters only for shortcuts
  (keys with Option or Command).

## Other key sources
- On-screen keyboard panel: `crates/screenpane-ui/src/keyboard.rs` (a Mac US keyboard; `Action::MacKey`), sent
  as complete presses by `macs::key_presses` in `xr.rs`.
- SteamVR keyboard: text from `screenpane-openvr`, sent by `steamvr::text_to_keys`.

## Tests
`keymap.rs` has unit tests (layouts, shortcuts, dead keys). They need libxkbcommon, so they do not link on the
Mac. Run them in the build container: `tools/container.sh cargo test -j 3 -p screenpane-hid`.
