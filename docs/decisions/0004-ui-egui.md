# 0004 Menus with egui, rendered into a quad layer

Status: built 2026-11-24 (the user asked to "start building the rest of the features"); the user still has to
see it in the headset and accept it.

## Context
- M3 needs menus in XR: connect, layout (one or two screens), size and distance, keyboard options.
- The app is all Rust on `openxr` + `ash` (ADR 0002, `docs/plan.md`). The picture is a quad layer that shows a
  Vulkan image we write (`screenpane-render`).
- The controller ray already gives a hit point on a quad (`screenpane-input`, M2).
- `egui-ash-renderer` 0.13.0 (MIT, https://github.com/adrien-ben/egui-ash-renderer) renders egui with ash into
  Vulkan images we own. Checked 2026-11-24 with `cargo tree`: it uses ash 0.38 (ours) and egui 0.36.
- Fallback named in `docs/plan.md`: StereoKit (stereokit-rust). It brings its own UI and hand/controller
  interaction, but also its own renderer and session. License, aarch64 support and 4K texture use are not
  checked.

## Decision
- Draw menus with egui into an offscreen image, render it with egui-ash-renderer, and show it as one more quad
  layer (in front of the screen panels, smaller).
- The controller ray hit on the menu quad gives egui its pointer position; trigger is the primary button.
- Use StereoKit only if egui-ash-renderer cannot work with our ash version or on the Frame's GPU.

## As built (2026-11-24)
- `crates/screenpane-ui`: the menu (egui), no Vulkan: settings in (`MenuState`), actions out (`Action`), with
  headless tests that click its buttons and drag a slider.
- `crates/screenpane-render/src/menu.rs`: `MenuRenderer` (render pass, cleared to transparent, sRGB output),
  with a GPU test (`tests/menu.rs`) that reads the drawn menu back.
- `screenpane-xr`: menu swapchain and quad layer; the left controller's menu button. The app: the ray on the menu
  gets the pointer; actions apply at once (passthrough, curtain, one or two screens, resolution, size, distance,
  height, recentre, quit). `--menu-open` starts with it open (the core XR test uses it).
- Fonts: egui's default fonts are compiled in (egui's `default_fonts` feature). Their licences (Ubuntu Font
  Licence, OFL, MIT; unverified list) are not in the AGENTS.md list (MIT/Apache/BSD): the user must agree, or we
  ship our own font.

## Consequences
- New dependencies: `egui` (MIT OR Apache-2.0), `egui-ash-renderer` (MIT).
- Menu rendering runs only when the menu is open or changed, so it does not cost time per frame.
- Text input in menus (host name) needs the keyboard path of ADR 0005.

## Look like the Steam Frame's menus (2026-12-11, user)
The user asked for menus that look like SteamVR's on the Frame, from screenshots of its Settings and Library pages:
- A navigation list on the left, like iOS. The chosen line has a blue ribbon on its left and a darker shade; a line
  under the ray is lighter. Before a session: Connect to a Mac (a new Mac, typed by hand), Your Macs, App settings.
  During a session: Screens, Macs, Microphone, App settings. Quit ScreenPane is at the bottom of the list (like
  SteamVR's Power).
- Buttons are outlines. Under the ray they fill with grey. The chosen option and the main action are Steam's blue.
- Neutral dark greys (no blue tint). Text fields are dark boxes with an outline; blue while they have the focus.
- The menu image is wider for the list: 1560x1260 pixels, 0.78 m (the same pixels per metre as before).
- Not checked in the headset yet. A software render of the egui output (scratch tool, not in git) showed the pages.

## Move bar and keyboard look (2026-12-11, user)
- The menu moves as in SteamVR: a bar (a pill) under the panel. Hold the trigger on it and the menu follows the ray,
  at the same distance from the hand, turned to face the head (`dragged_menu` in the app). The bar is a strip at the
  bottom of the menu image (`screenpane_ui::MOVE_STRIP`, transparent except the bar), so the image is 1560x1326.
  `Menu::moving()` says the bar is held. The place is not saved; Recentre ("Put in front of me") puts the menu back
  below the screens.
- The keyboard panel looks like the Steam Frame's keyboards (the user gave a third-party keyboard as an example, not
  to use: https://github.com/TaiKeid/steam-frame-full-keyboard): a dark navy body with round corners, filled key caps
  with a darker lower edge and no outline, quieter special keys, small letters (capitals with Shift), the shifted
  symbol above the plain one, and a blue edge on a latched modifier. The arrows are drawn: egui's default fonts have
  no arrow glyphs (checked with `Fonts::has_glyph`; only the command sign and the multiplication sign of the Mac key
  signs).
- Not checked in the headset yet. A software render of the egui output (scratch tool, not in git) showed both.

## A full-size keyboard (2026-12-11, user)
- The keyboard panel has, around the main keys: a row of the Mac's own keys (Mission Control, App Windows, Show
  Desktop, Apps, Spotlight, App Switcher), Cut, Copy, Paste, Undo and Redo on the left, and Insert, Home, Page Up,
  forward Delete, End, Page Down and the arrows on the right. No number pad (the user: not needed).
- The Mac's own keys send Apple's vendor keysyms, not shortcuts, so the Mac's shortcut settings do not matter (the
  user asked for this). Details and sources: `docs/keyboard.md`.
- The panel is 1560x540 pixels and 0.84 m wide, so each key keeps its size.

