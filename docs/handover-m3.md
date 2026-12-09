# Handover: M3 research and regression tests (stopped 2026-11-23)

Work stopped at the user's request, part way through. Nothing in this file is committed yet.
Last commit: `71d3c64` on `m0-workspace` (M1/M2 work).

## What the user asked for (2026-11-23, while away)
1. Research the UI framework and start building M3.
2. Commit, and add tests that show the main feature still works ("record streams or something").
3. Keyboard and mouse: pair a Bluetooth keyboard and mouse with the Frame, or use the Mac's own keyboard and
   mouse (the user sits at the Mac).
4. Two 4K screens, for more space.
5. Controllers are fine for pointing, but not for typing.

## Findings (with sources)

### pippin (vendor/pippin, pinned at 5f3cc89)
- Keyboard input exists: `Session::key(down, keysym)` takes X11 keysyms (`src/session/mod.rs`).
  `src/ui/keymap.rs` maps winit keys to keysyms and sends printable keys as the typed character (so the
  local layout counts). On the Mac, Super is Command and Alt is Option.
- One session per client machine: the media ports are fixed (pippin README, "Limitations").
- The display size is capped at a 3840x2160 backing store: `DisplayRequest::MAX_BACKING`
  (`src/proto/messages.rs`). The client sends this cap in SetDisplayConfiguration (fields 0x8A/0x8E).
  Whether the Mac accepts a larger cap is unverified.
- `SessionMode::Alt` logs in to a separate session. It does not give a second display of the same desktop.
- The host sends a display layout with a list of displays (`DisplayLayout.displays`). Our M0 log showed
  "1 display(s)" at 1080p.
- Cursor: the host sends cursor shapes (`Event::Cursor`) and pippin draws the cursor locally. It is unverified
  whether the host also sends the cursor position, or draws it into the video, when the Mac's own mouse moves
  it. This decides whether "use the Mac's own mouse" works.
- **Important:** pippin decodes all tiles with ONE decoder, one access unit at a time (`session/media.rs`,
  about line 820). The tile number comes from `origin` (the RTP side). `PIPPIN_DUMP_HEVC` writes every access
  unit to one file, but **without tile numbers**. So a dump can be decoded again, but the tiles cannot be
  placed. Our clip mode differs: it uses one decoder per tile.

### Frame (checked over ssh, 2026-11-23)
- User `steamos` is in the `input` group, and `/dev/input/event*` are `root:input rw`. The app can read
  keyboards and mice directly (evdev), without root.
- `libxkbcommon.so.0.13.2` and `/usr/share/X11/xkb` are there (keysym mapping with layouts).
- `bluetoothctl` is there. No Bluetooth keyboard or mouse was paired at the time.

### visionOS Mac Virtual Display (for comparison)
- Wide (21:9) and Ultrawide (32:9) modes need macOS 15.2+ and visionOS 2.2+. It shows ONE Mac display (the
  main one), made wider, not two displays. Pixel counts (5120x1440, 10240x2880) are user reports, unverified.
  Sources: https://support.apple.com/118521, https://www.macrumors.com/2024/11/04/visionos-2-2-beta-ultrawide-mac-virtual-display/,
  https://www.macrumors.com/2024/11/05/vision-pro-ultrawide-display/

### Libraries (from `cargo info` in the build container)
- `egui-ash-renderer` 0.13.0, MIT (https://github.com/adrien-ben/egui-ash-renderer). Renders egui with ash into
  our own Vulkan images. Whether its ash version matches our ash 0.38 is unverified.
- `evdev` 0.13.2, Apache-2.0 OR MIT.
- `xkbcommon` 0.9.0, MIT (turn off the default `wayland` feature).

## Proposed decisions (not yet written as ADRs)
- **ADR 0004, UI:** menus with egui, rendered by egui-ash-renderer into an offscreen image shown as a quad layer.
  The controller ray (from screenpane-input) gives egui its pointer. Fallback: StereoKit (stereokit-rust).
- **ADR 0005, keyboard and mouse:** a new crate `screenpane-hid` (Linux only). It reads evdev devices, grabs
  them (`EVIOCGRAB`) while the app runs, rescans for hotplug, maps keycodes to keysyms with xkbcommon
  (layout option, default to be decided; the user may use a non-US layout), and sends them with
  `Session::key`. Mouse: relative motion moves the pointer across the whole canvas (all panels), buttons and
  wheel go through `Session::pointer`. Keep the pure logic (mouse accumulator, panel mapping) in
  `screenpane-input`, so it is unit tested.
  Mac's own keyboard: it already types into the Mac with no work from us. Mac's own mouse: needs a live test
  of the cursor question above.
- **ADR 0006, two screens.** Options, in the order to try:
  1. One wide canvas (for example 7680x2160) in one session, shown as two angled panels (two quad layers with
     different `imageRect`s of one swapchain). Needs a pippin change to make `MAX_BACKING` configurable
     (upstream PR) and a test of what the Mac accepts.
  2. Two sessions. Needs configurable media ports in pippin (upstream PR), and the Mac must allow two HP
     sessions at once (unverified, probably not).
  3. One 4K canvas split over two panels: easy, but no extra pixels. Use it only to test the layout code.
  Also check `XR_KHR_composition_layer_cylinder` on the Frame's SteamVR (curved screen): not checked yet.
- **Upstream PR for recordings:** with `PIPPIN_DUMP_HEVC`, also write an index file next to the dump
  (`tile offset length time_us` per access unit). It is a small change near the `dump` write in
  `session/media.rs`. With it, `screenpane` can replay real Apple streams through one decoder, like pippin does.
  Write the patch in `docs/upstream/` as a file; never edit `vendor/pippin`.

## Done so far (not committed)
Session 1:
- `tools/make-fixtures.sh` and `fixtures/tiles-1080p/band0..3.hevc` (about 27 KB): 4 tiles of 1920x272, 4:4:4,
  BT.709 full range, WPP, 8 frames. Pattern: see the script and `crates/screenpane-render/tests/pipeline.rs`.
- `crates/screenpane-render/src/cpu.rs` (CPU reference of the shader, 2 unit tests) and `src/headless.rs`
  (`Headless` Vulkan device without OpenXR, `TargetImage`).

Session 2 (2026-11-23, resumed from this file). It had no ssh key and no Rust on the Mac account it ran as, so
it could not reach the build container or the Frame at first:
- `docker/Dockerfile`: added `mesa-vulkan-drivers` and `libxkbcommon-dev`.
- `crates/screenpane-render/tests/pipeline.rs` (dev-dependencies `pippin-core`, `screenpane-decode` added):
  fixtures decode to planar 4:4:4; CPU conversion shows the pattern; GPU matches the CPU (max difference 2,
  skip without Vulkan unless `SCREENPANE_REQUIRE_GPU=1`); `#[ignore]` replay of `tests/recordings/*.hevc` +
  `.idx`.
- `screenpane-decode`: `Assembly<T>` is generic and public, with 4 unit tests. Two behaviour fixes: a tile given
  twice for one frame replaces the first (before: it counted twice and could give out a frame with a missing
  tile), and tiles of frames older than the last complete frame are dropped.
- Fixed: `.gitignore` had `tests/`, which also ignored `crates/*/tests/`. Now `/tests/`. Same problem in the tar
  excludes of `tools/container.sh` and `tools/frame.sh` (bsdtar matches a plain pattern at any depth, checked):
  now `'^./tests'`, `'^./target'`, `'^./.docker-data'`.
- pippin branch `pr/dump-index` (was a patch file in `docs/upstream/`): `PIPPIN_DUMP_HEVC` also writes `<name>.idx`
  (`tile offset length time_us`). `git apply --check` passes on 5f3cc89; not compiled (it is pippin code, outside our build).
- ADRs 0004-0006 (proposed), `docs/m3-research.md`, `docs/testing.md` (Tests section).

Session 2, after ssh access was fixed: everything compiles. All tests pass in the container (lavapipe) and on
the Frame (Adreno 750). Fixed on the way: the chroma offset (128/255, not 0.5) and a teardown crash on Turnip
(`Headless` keeps its instance). Details: `docs/m3-research.md`, "Test results".

Session 3 (2026-11-23, after the first headset runs; findings in `docs/m3-research.md`): pointer freeze and
One Euro filter, analog trigger, `--session share|separate`, `--curtain on|off` (pippin fork branch, ADR 0007),
`--background passthrough|black`, `screenpane-hid` (evdev + xkbcommon, `--keyboard*`, `--mouse-speed`). All tests
pass in the container; built and smoke-run on the Frame (no headset, no keyboard paired).

Session 4 (2026-11-24): move/resize screens with the controller, `--layout dual` (pippin `set_max_backing`),
`--resolution dynamic`, `--audio`, `--reconnect`, Mac cursor shapes, core suite (`tools/frame-test.sh`, all
pass on the Frame unattended).

Session 4, later (2026-11-24): menu in XR (`screenpane-ui`, `MenuRenderer`, left menu button, `--menu-open`),
saved settings (`~/.config/screenpane/settings.conf`), reconnect, Mac cursor shapes. Core suite passes on the
Frame (all crates; XR test opens the menu).

## Next steps, in order
1. Live checks with the user: clicks (tune `PointerConfig`), the menu (readable? reachable?), passthrough,
   `--curtain off`, sound, cursor shape size, reconnect (Wi-Fi off and on), two screens (does macOS take
   7680x2160?), dynamic resolution, Bluetooth keyboard and mouse.
2. Done 2026-11-24: Connect page (on-screen keyboard, Bluetooth keyboard), launcher in the Frame's library
   (`tools/install-frame.sh`). Check it live: start ScreenPane from the library, type the password.
3. Rebuild the container image (Dockerfile change).

## Needs the user
- Push branch `screenpane` of the pippin fork (`cd vendor/pippin && git push -u origin screenpane`) before
  pushing this repo: the submodule points at commit 284b3a8 there.
- Accept ADR 0004 (menus) and egui's font licences (Ubuntu Font Licence, OFL), or ask for another font.
- Headset checks from M1/M2 (picture, cursor dot, controller profile name).
- Live run with the password: also check the cursor question (does the Mac's own mouse show on the virtual
  display?), and try a request larger than 3840x2160 once pippin allows it.
- Pair a Bluetooth keyboard and mouse with the Frame (`bluetoothctl`) to test `screenpane-hid`.
- Agree to open the two upstream pippin PRs (dump index; configurable `MAX_BACKING`, and maybe media ports).
