# ADR 0012: ScreenPane as a SteamVR overlay (OpenVR)

Status: accepted (user, 2026-12-07). Built. OpenXR removed (user, 2026-12-08).

## OpenXR is removed (user, 2026-12-08)
- The user tested the SteamVR version on the Frame: it looks good, so we do not go back to OpenXR. User: "probably
  better to just get rid of openxr to not waste time trying to backport anything."
- Targets: the Steam Frame, and Steam on a Windows desktop. Other XR runtimes do not matter. (Windows: not built or
  planned yet; pippin's core is Linux only.)
- Removed: `crates/screenpane-xr`, the app feature `steamvr`, the dependency rename. Do not backport to OpenXR.
- If SteamVR does not hold up, the old code is in git: `git show d7462be:crates/screenpane-xr/src/lib.rs` (the last
  commit with the OpenXR app). Reviving it is then new work, not a switch.
- The sections below that speak of a way back, or of the feature `steamvr`, are history.

## Context
- The user wants ScreenPane as an overlay (on top of other apps), curved screens, a dashboard tab and the SteamVR
  keyboard. Our OpenXR app cannot do these: SteamVR on the Frame has no cylinder layer (`docs/m3-research.md`), and an
  OpenXR app is the scene app.
- The user wants a small change that we can undo. The OpenXR version gets no new features for now.
- OpenVR SDK 2.15.6 (github.com/ValveSoftware/openvr, commit 0924064, BSD-3-Clause) has `SetOverlayCurvature`,
  `CreateDashboardOverlay`, `ShowKeyboardForOverlay`, overlay action set priorities, and Linux arm64 libraries.

## Decision
- New crate `crates/screenpane-openvr`. It has the **same public API** as `screenpane-xr` (`Xr`, `FrameInput`,
  `FrameInfo`, `CursorDraw`, `UiPanel`, `Status`). The app selects it in `apps/screenpane/Cargo.toml`:

  ```toml
  screenpane-xr = { package = "screenpane-openvr", path = "../../crates/screenpane-openvr" }
  ```

  The app code keeps `use screenpane_xr::...`.
- `crates/screenpane-xr` (OpenXR) stays in the workspace, unchanged, and must compile.
- What OpenXR cannot do is in one place: `crates/screenpane-openvr/src/extras.rs` (curve, keyboard, dashboard) and
  `apps/screenpane/src/steamvr.rs` (the app's calls to it), behind the app's Cargo feature `steamvr` (default on).
- The curve geometry (hit test, cursor position) is pure math in `screenpane-input`. Curve 0 = flat = as before.
- Our own keyboard panel stays in the code but is off when the feature `steamvr` is on.

**To go back to OpenXR:** not possible with a switch since 2026-12-08 (see above).

## Steps (one worker each, one after the other)
1. `screenpane-openvr`: build the OpenVR client library and bindings; safe start/stop; example `overlay-test` that
   shows a sharp 4K test picture, flat or curved. It answers the sharpness question in the headset.
2. Picture: the full `Xr` API with overlays (screens, menu, stats, cursor). Then the app uses the new crate.
3. Controllers: action manifest, aim rays, buttons, focus. A game must keep its input when the ray is not on
   ScreenPane.
4. Curved screens: geometry, menu setting, saved setting; one or two screens.
5. SteamVR keyboard in place of our panel.
6. Dashboard tab: show, hide and recentre the screens.

Headset checks after steps 1, 3, 4, 5 and 6 (the Frame was off on 2026-12-07).

## Unverified
- Sharpness of real Mac text in an overlay compared with the OpenXR quad layer (the test picture is sharp).
- The cost of `SetOverlayTexture` at 4K and 60 pictures/s (the runtime may copy the picture).
- What is behind the overlay when no app runs (passthrough or the SteamVR background), and if an overlay can select
  passthrough.
- The pose path `/pose/tip`, and `trigger` mode with `pull` on the grip, in our bindings.
- That the action set priority keeps game input (needs "Experimental overlay input overrides").
- If the SteamVR keyboard can send cmd, control and option. If not, shortcuts need a Bluetooth keyboard or our panel.
- That `VREvent_Keyboard_t::uUserValue` is set in the Closed and Done events (`openvr.h` says "caller specified
  opaque token"). If it is 0 there, the late Closed event of an older keyboard is not filtered.
- That a dashboard overlay keeps `SetOverlayWidthInMeters` (1.6 m) and takes mouse events from both controllers
  (we use the last event; a `FocusLeave` of one hand clears the pointer).
- That `IsActiveDashboardOverlay` is true exactly while our tab is the open page.
- That SteamVR gives the game the controllers when our action set has priority 0 and the screens are hidden.

## First headset test (2026-12-08, SteamVR 2.18.2, SteamOS 0.4.5)
- `overlay-test` started with no error but showed nothing, and `SetOverlayTexture` took 0.00 ms. Cause: the code asked
  for `IVROverlay_029` and `IVRInput_012`, but our header (SDK 2.15.6) has `_028` and `_011`. This SteamVR has both
  versions, so it gave a table with another layout and no error. Fixed: the versions are constants in `runtime.rs`,
  and a test compares them with the header.
- Tested again after the fix (SteamOS 0.5.11): the picture shows. The user: flat is sharp, curved (0.2) is also sharp.
  Moire on the test picture is very noticeable. The picture has about 57 px per degree (3840 px, 1.6 m wide at 1.2 m)
  and 1 px patterns, so some moire is expected; real Mac text is not judged yet.
- SteamVR copies the picture: its log (`vrclient_overlay-test.txt`) shows "Created remote Vulkan image", three times,
  3840 x 2160 (full size), format 43 (RGBA8 sRGB), 44.8 MB each. That is 4/3 of the picture's 33.2 MB, so it probably
  has mipmaps (unverified).
- Controller type strings: headset `frame_hmd`, controller `frame_controller`.

- ScreenPane over another app works: the screens stay visible and the controller ray works on them (user). With the
  other app the loop fell to 28 to 50 turns/s at times (log); without it, about 90.

## FFmpeg 8 and old bindings (2026-12-08)
- The SteamOS update (0.4.5 to 0.5.11) changed FFmpeg 7 (libavcodec 61) to 8 (libavcodec 62). Cargo kept the bindings
  of 2026-11-23 (FFmpeg 7), so `decode_error_flags` was read at a wrong offset: 100% of the pictures counted as damaged
  (0% in all logs before), also in seconds with no packet loss, and the app asked for a keyframe again and again (about
  4 per second arrived). The user saw compression artifacts and low fps.
- First fix: `tools/frame.sh` built `pippin-core` again when the FFmpeg version on the Frame changed. Now FFmpeg is in
  the app, so this cannot happen again (ADR 0013).

## Full test on the Frame (2026-12-08, after OpenXR was removed)

- `tools/frame-test.sh --no-fail-fast`: 277 passed, 0 failed, 5 ignored. Nobody wore the headset.
- Two tests in `core_xr.rs` failed first. They looked for OpenXR log lines ("menu swapchain", "submitting blend mode
  ALPHA_BLEND"). They now look for the overlay's log lines. No test checks passthrough now: the overlay has none.
- With the 1080p test streams the loop runs at 88 to 91 turns/s, and SteamVR accepts every picture.
- `wlan0` was on 6 GHz (6135 MHz, 160 MHz) in this run. It was on 5 GHz in the headset test.

## Second headset test (2026-12-08, user) and fixes

The user: no artifacts any more; menu, curve, grip move and resize work; a heavy VR game under ScreenPane "worked very
well" (headset at 80 Hz). Problems and fixes. The user tried the fixes the same day: "it's perfect" (log: one and two
screens, our keyboard, 6 GHz Wi-Fi, loop median 81 turns/s):
- The trigger clicked only at the very end of the pull. Now it clicks at 0.7 and lets go at 0.55, from the analog value
  (`trigger_clicked`). 2026-12-11 (user): 0.6 and 0.45. The menu, the keyboard and the PIN pad take their click from the
  same value.
- The pointer and held screens shook, and a click landed beside the target. Changes: the hand pose is the pose now, not
  a predicted one; one pull of the trigger freezes the pointer once (a resting finger froze it again and again); the
  freeze distances are angles seen from the hand (2 degrees before the click, 1.3 with a button held; before: 3 cm on
  the screen, which is 0.8 degrees at 2.08 m); the One Euro filter uses a velocity with a direction; a held screen has
  the same filter; with the grip held, only the stick's bigger direction counts.
- While the SteamVR keyboard is open, SteamVR makes our controller actions inactive (log), and a click beside it closes
  it, also without `KeyboardFlag_Modal`. So our own keyboard panel is the default again; `--steamvr-keyboard` shows the
  SteamVR one.
- Two curved screens with a side angle overlapped: the joint used the flat width. Now they meet at the curved edges,
  and the angle is at least the curve of one screen.
- "7680x2160 is too big" with two displays was false: the check used the canvas of both. Now each display alone.
- Three menu pages ran into the bottom buttons. The menu is 1200x1260 pixels (was 1080), and a test checks it.
- The menu's sliders sent a rounded size, distance and height on their own. Fixed.
- The Background choice (Room / Black) did nothing in an overlay; SteamVR has its own setting. Removed, with
  `--background`.
- `ComputeOverlayIntersection` finds no hit with the headset off, also for a flat overlay: it cannot check our curve.

## Step 3 (controllers, built 2026-12-07, not tested in XR)
- `bindings_frame_controller.json` (2026-12-08): the button names are from the Frame's own file
  `/opt/steamvr/drivers/frame_controller/resources/input/frame_controller_profile.json`. Before, SteamVR remapped our
  Oculus Touch bindings, but not `application_menu`, so the menu button did nothing.
  Menu: left `view`, right `menu`. Keyboard: left `dpad_right`, right `x`. Right click: left `dpad_left`, `dpad_up`,
  right `b`, `y`. Left click: trigger or bumper.
- While a game (scene app) runs, the menu and keyboard buttons work only with that hand's ray on a ScreenPane panel.
- `src/input.rs`: manifest and bindings in `crates/screenpane-openvr/actions/` (built in, written at start to
  `$XDG_DATA_HOME/screenpane/openvr/`). One action set `/actions/screenpane`, the actions of `Controls` in the
  OpenXR crate. Setup failure: warn and no controllers.
- Priority: a hand whose ray is on a panel (screens, menu, stats, keyboard) gets the action set with
  `k_nActionSetOverlayGlobalPriorityMin`, a hand that holds trigger or grip keeps it until it lets go
  (`choose_high`). Else priority 0. Works only with the SteamVR developer setting "Experimental overlay input
  overrides".
- `focused()` is false while the dashboard is open; `hands` stay default then.

## Step 4 (curved screens, built 2026-12-07, not tested in XR)
- `screenpane-input`: `Screen::curve_radius_m` (None = flat). A curved screen is a piece of a vertical cylinder; the
  middle is at `center`, the axis is one radius toward the viewer, `width_m` is the arc length, the arc is at most
  180 degrees (the radius is raised if needed). `hit_local`, `point` (the lift goes along the surface normal) and
  `yaw_at(u)` (the yaw of the surface, for the cursor) follow the curve. `pitch` is for flat panels only.
- `Layout::curve` (0..1, default 0): radius = `distance_m / curve`; 1.0 is a circle around the user, and two screens
  then touch with only the gap between them. Menu, stats and keyboard panels stay flat. With a side angle, the
  curved edges meet too.
- Menu: Screens tab "Curve" (Flat 0, Slight 0.5, Around me 1), option `--curve`, one app setting `curve` (not per
  Mac). It is shown only with the app feature `steamvr`; without it the curve is 0.
- `screenpane-openvr` calls `SetOverlayCurvature(width / (2 PI r))` when the value changes (formula in `openvr.h`).
- Unverified: that SteamVR keeps the middle of a curved overlay at the overlay's transform (our geometry assumes it).

## Step 5 (SteamVR keyboard, built 2026-12-07, not tested in XR)
- `extras.rs`: `show_keyboard` calls `ShowKeyboardForOverlay` for the first screen overlay in "minimal" mode (arrow
  keys, no Done key): each key is a `VREvent_KeyboardCharInput` (UTF-8, or an ANSI escape for the arrows).
  `SetKeyboardTransformAbsolute` puts it where our own panel would be. `hide_keyboard` calls `HideKeyboard`.
- Events come from the screen overlay's own queue (`PollNextOverlayEvent`), not the global one, so a key comes once.
  `KeyboardEvent` never shows its text in `Debug`.
- The app (`apps/screenpane/src/steamvr.rs`, `text_to_keys`) turns the text into Mac key presses (Shift for capitals).
  They go to the Mac of the last pointer position. Not while the Connect page or the Mic tab has a text field.
- Not the default since 2026-12-08 (see "Second headset test"): `--steamvr-keyboard`.

## Step 6 (dashboard tab, built 2026-12-08, not tested in XR)
- `extras.rs`: `create_dashboard` calls `CreateDashboardOverlay` (main and thumbnail handle). The thumbnail is an
  icon from `assets/icon-128.png` (`thumbnail_rgba`). The page has `VROverlayInputMethod_Mouse` and a mouse scale equal to its
  pixel size (1000x600). `dashboard_pointer` polls the page's events (mouse move, left button down and up, focus
  leave). OpenVR's mouse Y starts at the bottom (`VREvent_Mouse_t`): `mouse_y_from_top` converts it.
- The page is `screenpane-ui/src/dashboard.rs` (egui): "Hide screens" / "Show screens", "Recentre", "Quit ScreenPane".
  The app draws it only while `IsActiveDashboardOverlay` is true, and only when the tab just opened, the label
  changed or the pointer is on the page (`should_draw_page`). The picture goes the same way as the other panels
  (premultiplied, `TRANSFER_SRC_OPTIMAL`). Recentre and Quit push the menu's own `Action::Recentre` and
  `Action::Quit`. If creation fails, the app warns and goes on without the tab.
- Dashboard mouse input does not use `focused()` (false while the dashboard is open): the page has its own queue.
- Hidden screens (`Xr::set_hidden`, not saved; the app starts with the screens shown): no overlay is shown, no Mac
  picture is drawn or given to SteamVR, the controllers are not read and both hands get action set priority 0, so the
  game has them. At the moment of hiding the app sends the key-ups of held keys and a button release to the Mac, and
  closes the SteamVR keyboard. The streams stay connected and are serviced as before (pictures are taken from the
  stores; a new tile replaces the old one). Bluetooth keyboard and mouse events are dropped while hidden. On
  showing again the app asks every Mac for a keyframe. The loop keeps its pacing (the frame sync wait, and a short
  sleep like when the headset is off).
- Keyboard fix: each SteamVR keyboard gets a number as its user value (`ShowKeyboardForOverlay`, `uUserValue`).
  `stale_keyboard_event` drops an event whose value is not the current one (0 counts as current). A late Closed
  event of the first keyboard no longer turns the button off after a quick hide and show.

## SteamVR keyboard with SteamVR's laser on the screens: tried, removed (2026-12-11)
- Research: normal apps on the Frame (gamescope windows) get text from Steam's keyboard through gamescope's input
  method (https://github.com/ValveSoftware/SteamVR-for-Linux/issues/1080; https://github.com/Izimzizi/frame-keyboard,
  `src/output-plan.js`). An OpenVR overlay is not a gamescope window; for it the path is `ShowKeyboardForOverlay` and
  `VREvent_KeyboardCharInput`, which we use.
- Tried: while the keyboard was open, the screen overlays took mouse input from SteamVR's laser
  (`VROverlayInputMethod_Mouse`, scale 1x1), turned into Mac pointer events; the keyboard was shown again when a
  click on a screen closed it; Done key on; the SteamVR keyboard as the default. It built and passed the tests.
- Headset test (user, 2026-12-11): it did not work ("it still does something weird"). Removed. Our own keyboard panel
  stays the default; `--steamvr-keyboard` is unchanged.
