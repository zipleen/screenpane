# ScreenPane plan

Goal: an app that is easy to install on the Steam Frame and gives Apple High Performance screen sharing in XR,
like visionOS Mac Virtual Display. Base: pippin (ADR 0003). Layout: ADR 0002.
It is a **Frame-native XR app** (a SteamVR overlay since ADR 0012, before that OpenXR; started from the Frame's library), not a Linux desktop window
(user, 2026-11-23: "I would not like this to run on the linux desktop - it has to be a frame native app").

## M0 — workspace (done 2026-11-23)
- Add upstream pippin as the submodule `vendor/pippin`, pinned (no fork).
- `crates/pippin-core`: shim crate that compiles pippin's core modules with `#[path]` (ADR 0002).
- Empty workspace with `apps/screenpane` that connects with `pippin-core` and prints stats (no picture).
- Build and run on the Frame over ssh. Done when: `screenpane` connects to the Mac and logs decode stats.
  Result: 4K canvas (4 tiles of 3840x544), 36-45 pictures/s per tile, decode 2.8 ms per tile (decoder spike doc).
  Follow-up: the session dropped after 40 s (cause unknown); no reconnect yet.

## M1 — first XR picture (in progress: pipeline runs, see docs/m1-xr-picture.md)
- `screenpane-xr`: OpenXR session on SteamVR, one quad layer 2 m in front, recentre.
- `screenpane-render`: upload 3 planes per tile into Vulkan images, YCbCr->RGB shader, one 4:4:4 texture.
- `screenpane-decode`: 4 tile decoders pinned to cpu2-7; option to dump each tile's Annex B stream (for `hevcbench`).
- Ask the Mac for 3840x2160 (no window limit in XR). Done when: 4K at 60 fps shows, with decode p95 and
  glass-to-glass latency measured (closes the 4K question of the decoder spike).

## M2 — input (about 1 week)
- Controller ray to pointer on the quad, triggers to clicks, stick to scroll.
- Keyboard: SteamVR overlay keyboard or a Bluetooth keyboard (decide after a test).
- Done when: you can use the Mac from the Frame without taking the headset off.

## M3 — like visionOS (built 2026-11-23/24; headset checks open)
Built (details: `docs/m3-research.md`, `docs/testing.md`): steady controller clicks, Bluetooth/USB keyboard and
mouse (any xkb layout), share or separate session, curtain on/off, passthrough, audio, move/resize screens with the
grip, one or two screens (two Mac displays, two video streams: ADR 0009), fixed or dynamic resolution, reconnect, the Mac's cursor shapes, a
menu in XR, saved settings, and a core test suite that runs on the Frame unattended (`tools/frame-test.sh`).
Open:
- Headset and live checks with the user (`docs/handover-m3.md`, "Next steps").
- Curved screen: the Frame's SteamVR has no cylinder layer; would need our own rendering.
- Loss: test `--after-loss conceal`, Wi-Fi 6E/7 close to the router.
- Packaging: done as a non-Steam shortcut (`tools/install-frame.sh`, 2026-11-24): password on the Connect page in
  XR. A package to download, with its own FFmpeg, built by GitHub: ADR 0013 (2026-12-08). Flatpak not tried.

## XR stack and fallback
- Default: all Rust, `openxr` + `ash` (+ maybe `egui` for menus), as in ADR 0002.
- Fallback: if M1 gets stuck on low-level OpenXR or Vulkan work, use StereoKit, through stereokit-rust or a small
  C++ front end. It could also give menus and controller/hand interaction for M2/M3. Not checked yet: license,
  aarch64 Linux support, and whether it can show our own Vulkan texture at 4K (user idea, 2026-11-23).

## Open questions
- Can a Flatpak app reach the SteamVR OpenXR runtime on the Frame? (unverified)
- Vulkan and OpenXR dev headers on SteamOS (read-only root): toolbox, Flatpak SDK, or vendored headers?
- Would pippin's owner want a library target (so the shim can go)?
