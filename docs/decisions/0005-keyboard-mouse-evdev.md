# 0005 Keyboard and mouse: read evdev devices on the Frame (screenpane-hid)

Status: proposed 2026-11-23 (not yet decided by the user).

## Context
- User, 2026-11-23: controllers are fine for pointing, but not for typing. Options named by the user: pair a
  Bluetooth keyboard and mouse with the Frame, or use the Mac's own keyboard and mouse (the user sits at the
  Mac).
- pippin sends keys with `Session::key(down, keysym)` (X11 keysyms, `vendor/pippin/src/session/mod.rs`).
  `vendor/pippin/src/ui/keymap.rs` maps winit keys to keysyms and sends printable keys as the typed
  character, so the local layout counts. On the Mac, Super is Command and Alt is Option.
- An XR app on SteamVR gets no desktop keyboard focus. Checked over ssh on 2026-11-23: user `steamos` is in
  the `input` group and `/dev/input/event*` are `root:input rw`, so the app can read keyboards and mice
  directly (evdev) without root. `libxkbcommon.so.0.13.2` and `/usr/share/X11/xkb` are on the Frame.
  `bluetoothctl` is there; no Bluetooth keyboard or mouse was paired at that time.
- Crates (from `cargo info`, 2026-11-23): `evdev` 0.13.2 (Apache-2.0 OR MIT), `xkbcommon` 0.9.0 (MIT; turn
  off the default `wayland` feature).
- The Mac's own keyboard types into the Mac with no work from us. Whether the Mac's own mouse moves the
  cursor on the virtual display, and whether we see that cursor, is unverified (needs a live test).

## Decision
- New crate `screenpane-hid` (Linux only). It:
  - finds keyboards and mice in `/dev/input/event*`, rescans for hotplug, and grabs them (`EVIOCGRAB`) while
    the app runs, so SteamOS does not also act on the keys;
  - maps keycodes to keysyms with xkbcommon. The layout is an option (`--xkb-layout`); the default is to be
    decided with the user (they may use a non-US layout);
  - sends keys with `Session::key`, and mouse buttons and wheel through `Session::pointer`.
- Relative mouse motion moves one pointer over the whole canvas (all panels of ADR 0006). The pure logic
  (motion accumulator, panel mapping) goes in `screenpane-input`, so it is unit tested without devices.
- App option `--keyboard auto|off` (auto: use any keyboard found).

## Consequences
- A grabbed keyboard does not work for SteamOS while ScreenPane runs. Release the grab when the app pauses or
  stops (also on a crash: the kernel releases it when the file closes).
- A key combination to leave the grab (for example to get back to SteamOS) must be chosen.
- Needs a paired Bluetooth keyboard and mouse to test (user).
