# 0004 Menus with egui, rendered into a quad layer

Status: proposed 2026-11-23 (not yet decided by the user).

## Context
- M3 needs menus in XR: connect, layout (one or two screens), size and distance, keyboard options.
- The app is all Rust on `openxr` + `ash` (ADR 0002, `docs/plan.md`). The picture is a quad layer that shows a
  Vulkan image we write (`screenpane-render`).
- The controller ray already gives a hit point on a quad (`screenpane-input`, M2).
- `egui-ash-renderer` 0.13.0 (MIT, https://github.com/adrien-ben/egui-ash-renderer) renders egui with ash into
  Vulkan images we own (from `cargo info` in the build container, 2026-11-23). Whether its ash version matches
  our ash 0.38 is unverified.
- Fallback named in `docs/plan.md`: StereoKit (stereokit-rust). It brings its own UI and hand/controller
  interaction, but also its own renderer and session. License, aarch64 support and 4K texture use are not
  checked.

## Decision
- Draw menus with egui into an offscreen image, render it with egui-ash-renderer, and show it as one more quad
  layer (in front of the screen panels, smaller).
- The controller ray hit on the menu quad gives egui its pointer position; trigger is the primary button.
- Use StereoKit only if egui-ash-renderer cannot work with our ash version or on the Frame's GPU.

## Consequences
- New dependencies: `egui`, `egui-ash-renderer` (MIT). Check that the ash versions match before writing code.
- Menu rendering runs only when the menu is open or changed, so it does not cost time per frame.
- Text input in menus (host name) needs the keyboard path of ADR 0005.
