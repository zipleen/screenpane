# Keyboard and mouse handling

How a key gets from a keyboard to the Mac, and how the Mac's pointer is drawn. Why: ADR 0005 (`decisions/0005-keyboard-mouse-evdev.md`).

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

## Mouse pointer (cursor shapes)
- The Mac sends each cursor picture once, with an id. Later it sends only the id (0x0 size, no picture).
  pippin keeps 64 pictures (`MAX_CACHED_CURSORS` in `vendor/pippin/src/session/control.rs`) and clears them all
  when it is full. Then an id alone comes out of pippin as a 0x0 shape with no picture.
- `apps/screenpane/src/xr.rs` (search `cursor_shapes[fi]`) decides what to draw:
  - a 0x0 shape with an (empty) picture: the Mac hid its pointer (macOS does this while you type);
  - an id alone: our own copy (`Xr::set_cursor_shape` in `crates/screenpane-openvr/src/xr.rs` keeps 256, oldest out first), else a hide id we saw
    before, else our dot. It never hides the pointer for an unknown id.
- Bug fixed 2026-12-10: every 0x0 shape hid the pointer. A long session used more than 70 cursor ids, so
  pippin's cache was cleared and the pointer stayed hidden until the Mac sent a new picture.
- The log line `pointer not drawn: <why>` says why the pointer is not drawn, each time that changes.

## Open: keys that do not arrive (rare)
Reported 2026-12-10, cause unknown. Checked in the logs of that day: no input device went away and came back,
and the session did not reconnect while typing. Each second the log has `pointer events N, key events M`
(counts only, never the keys). Next time, note the time, so we can read the log around it
(`~/.local/state/screenpane/run-*.log` on the Frame).

## Tests
`keymap.rs` has unit tests (layouts, shortcuts, dead keys). They need libxkbcommon, so they do not link on the
Mac. Run them in the build container: `tools/container.sh cargo test -j 3 -p screenpane-hid`.
