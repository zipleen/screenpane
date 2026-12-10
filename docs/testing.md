# Build and test

## Where things build
- **Mac (VM, shared folder):** edit code here. `cargo build` stops in `pippin-core`: pippin's session code calls
  `set_tcp_user_timeout`, which `socket2` has on Linux only (`vendor/pippin/src/session/mod.rs`). Everything else
  compiled on 2026-11-23 (FFmpeg 8 bindings included). A `cfg(target_os = "linux")` guard is a good upstream PR.
- **Frame:** builds and runs everything. Rust is in `~/.cargo` (rustup, cargo 1.100.0); clang, make
  and the ALSA headers are installed.
- **FFmpeg** is part of the app (ADR 0013). `tools/ffmpeg.sh` builds it one time in `target/ffmpeg-*`; the scripts in
  `tools/` call it. If you run `cargo` by hand, run `tools/ffmpeg.sh` first: without it, cargo takes the system's
  FFmpeg.

## Mac setup
- Rust: rustup, `~/.cargo/bin` (minimal profile).
- Build output must not be on `/Volumes/My Shared Files`: it cannot memory-map object files ("memory map must have a
  non-zero length"). Use a local target dir:

```sh
export CARGO_TARGET_DIR="$HOME/Library/Caches/screenpane-target"
```

## Build container (Raspberry Pi arm64 or x86-64)
`docker-compose.yml` + `docker/Dockerfile`: Debian trixie, Rust 1.100.0 (rustup), clang/libclang, FFmpeg dev
headers (7.1 in trixie - unverified exact version), ALSA, Vulkan headers, glslc. Same file on both
architectures (`debian:trixie` is multi-arch). Not tested yet (no Docker on the Mac VM).

1. Put your public key(s) in `SSH_AUTHORIZED_KEYS` in `docker-compose.yml`.
2. Start it from the repo folder (with `git submodule update --init` done), with your host user id:

```sh
DEV_UID=$(id -u) docker compose up -d --build
```

3. Log in (key only; no passwords, no root login):

```sh
ssh -p 2222 dev@<host>
```

- Host folders, no Docker volumes: the repo folder (`SCREENPANE_SRC`, default the compose folder) is
  `~/work/screenpane` in the container, so edits on either side are the same files. Build output, cargo caches and
  the ssh host key are in `SCREENPANE_DATA` (default `./.docker-data`, ignored by git). Build output is `~/target`
  (`CARGO_TARGET_DIR`), not inside the repo.
- `DEV_UID` must be your host user id, or files the container writes in the repo belong to another user.
- `dev` has passwordless sudo **inside the container only**, to add packages while we work.
- The SSH host key is kept in `.docker-data/ssh-host-keys`, so its fingerprint stays the same; the container log
  prints it on start (`docker compose logs build`).
- arm64 (Raspberry Pi) has the Frame's CPU architecture: release binaries may run on the Frame if its glibc is
  the same or newer (unverified). x86-64 builds are for compile checks and tests only.
- What it cannot do: SteamVR, the XR display and the Frame's Wi-Fi path. Real runs stay on the Frame.

### Build in the container from the Mac
`tools/container.sh build` copies the Mac's working tree to `~/src` in the container (not to the mounted host
checkout) and runs `cargo build --release` there. Also `check`, `test`, `clippy`, `cargo <args>`.

Checked 2026-11-23 (Raspberry Pi container, arm64): the release binary runs on the Frame as is. It needs at most
`GLIBC_2.34` (Frame: glibc 2.39) and links `libavcodec.so.61` (container FFmpeg 7.1, Frame FFmpeg 7.0, same ABI
major version). All libraries were found on the Frame (`ldd`).
(Before ADR 0013: the app now has its own FFmpeg.)

## The package for other people (ADR 0013)
- `tools/container.sh package` builds it in the container and copies it to `dist/`: `.tar.gz`, `.zip`, `SHA256SUMS`.
- GitHub: the workflow `Package` tests and builds it on each push to `main` and each pull request. Get it from the run
  page, under Artifacts.
- Release: set `version` in `apps/screenpane/Cargo.toml`, build once (for `Cargo.lock`), commit, then push the tag
  `v<version>`.

## Build and run on the Frame
`tools/frame.sh` copies the workspace with tar over ssh (not rsync: macOS openrsync misreads remote paths), then builds.

```sh
tools/frame.sh build
tools/frame.sh run <mac-host> -u <user> --seconds 60 --stats-json stats.jsonl
```

`run` pins the app to the fast cores (`taskset -c 2-7`) and asks for the password on the terminal.
The Frame goes to sleep: wake it if ssh times out.

### Two Macs at the same time (ADR 0011)
Headless, both passwords on the terminal (first Mac, then second). Both sessions share UDP 5900-5902, each socket
connected to its own Mac (the two Macs need two IP addresses). Pass: both logs (`mac{n=1}`, `mac{n=2}`) show pictures per tile for 60 s.

```sh
tools/frame.sh run stats <mac1> -u <user> --second-host <mac2> --second-user <user2> --seconds 60 --stats-json two.jsonl
```

In XR (step 4, to test): both passwords on the terminal, first Mac, then second. The canvas has the columns of
Mac 1, then Mac 2, and one screen per column. `--layout dual` means two displays per Mac (four screens).
`--second-host` needs the terminal: the Connect page in XR does not start a second Mac yet. These options are not
saved in the settings file. The second Mac's `--stats-json` file has `-2` before the extension. The stats panel (two Macs) shows one chart line per Mac.

```sh
tools/frame.sh run xr <mac1> -u <user> --second-host <mac2> --second-user <user2> --password-prompt terminal
```

Two clip sources side by side (no Macs): two columns, two screens.

```sh
tools/frame.sh run xr --clip-dir clips --clip-dir2 clips2 --seconds 20 --always-draw --snapshot snap.ppm
```

## Unattended tests on the Frame (no Mac, no password)
Clips: convert the stage 1 band clips to Annex B once (`ffmpeg -i band0.mkv -c copy -bsf:v hevc_mp4toannexb -f hevc
band0.hevc`, same for 1-3) into `~/screenpane/clips/` on the Frame. Then, over ssh (SteamVR must be running):

```sh
screenpane xr --clip-dir clips --seconds 20 --always-draw --snapshot snap.ppm
```

`--always-draw` draws even when nobody wears the headset; `--snapshot` saves the converted picture (PPM).

## Start from the Frame's library (2026-11-24)
- Install or update: `tools/install-frame.sh` (builds on the Frame, installs `~/screenpane/ScreenPane`, adds it to
  the Steam library once with `steamos-add-to-steam`; Steam must be running).
- In the headset: start **ScreenPane** from the library. The Connect page shows (Mac, account, password, on-screen
  keyboard; a Bluetooth keyboard types too). After the first connection the Mac and account are saved; the
  password never is. A wrong password, or a session that ends for good, brings the Connect page back.
- Menu pages before a session (2026-11-28): Macs (profile cards, + New Mac, App settings, USB cable card), Login
  (password, Show/Hide, Save it with a PIN, number pad on the PIN field), Edit Mac (tabs Mac and Options: the
  options are saved with the profile), App settings (View, Input, Debug). Saved passwords: ADR 0008.
- Menu tabs when connected: Screens (screens, resolution, size, distance, height, side angle), Mac (Add a Mac,
  disconnect), Mic, App (View, Input, Debug). Changing Screens, Resolution, Side angle or Mic updates the
  profile in use. A white dot shows where the ray hits the menu.
- "Show" sends the password to the menu panel (memory only, never saved or logged): do not use it with others
  watching. Tests: `screenpane-ui` tests click each widget by name ("Label: Option") and check that every widget
  fits in the 800x720 point panel.
- Logs: `~/.local/state/screenpane/run-*.log` on the Frame (the last 10; never the password or typed keys).
- From a terminal, `tools/frame.sh run xr ...` still asks for the password there (`--password-prompt terminal|xr`).

## Core test suite (run it before every commit)
`tools/frame-test.sh` syncs the tree to the Frame and runs every test there, unattended (nobody wears the
headset; SteamVR must run). Exit code 0: the core features still work. It runs with `SCREENPANE_REQUIRE_GPU=1`
and `SCREENPANE_XR_TEST=1`, one test at a time. The core tests:

| Feature | Test |
|---|---|
| Decode Apple-like tiles (4:4:4 HEVC) | `screenpane-render/tests/pipeline.rs`: `every_fixture_tile_decodes_to_planar_444` |
| Colour conversion (CPU reference) | `pipeline.rs`: `cpu_conversion_shows_the_pattern`; `cpu::tests` |
| GPU conversion = CPU reference | `pipeline.rs`: `gpu_conversion_matches_cpu_reference` (Adreno on the Frame) |
| The app in XR, end to end | `apps/screenpane/tests/core_xr.rs`: `xr_app_shows_the_test_streams` (real app as a SteamVR overlay, fixtures, picture checked) |
| Two Macs side by side (two clip feeds) | `core_xr.rs`: `xr_app_shows_two_feeds_side_by_side` (`--clip-dir2`, 3840 px canvas, both halves checked) |
| Audio can play | `core_xr.rs`: `audio_can_play_on_the_frame` |
| Launcher: starts with no terminal, Connect page | `core_xr.rs`: `launcher_starts_on_the_connect_page` (runs `tools/ScreenPane`) |
| Connect page and on-screen keyboard | `screenpane-ui`: `connect_page_*`, `keyboard_keysyms_become_text` |
| Saved passwords (encrypted, 0600, bound to the Mac) | `apps/screenpane/src/vault.rs` tests |
| Saved settings | `apps/screenpane/src/settings.rs` tests (never a password) |
| Menu: actions, GPU drawing, in XR | `screenpane-ui` tests; `screenpane-render/tests/menu.rs`; `core_xr.rs` (`--menu-open`) |
| Whole frames only | `screenpane-decode`: `assembly_*` |
| Pointer and clicks | `screenpane-input`: click, freeze, drag, filter, mouse tests |
| Screens: hit test, two panels, move/resize | `screenpane-input`: `turned_panel_*`, `two_panels_*`, `grip_*`, `stick_click_*` |
| Keyboard layouts | `screenpane-hid`: `keymap::tests` |
| Microphone protocol, pairing, saved pairing | `screenpane-mic` tests; `screenpane` `mic::`, `vault::` |
| pippin protocol, RTP, reconnect policy | pippin's own tests (compiled by `pippin-core`) |

Seen once (2026-11-24): `launcher_starts_on_the_connect_page` failed when the suite ran about 10 s after a live
ScreenPane session was stopped; it passed alone and in the next full run. Probably SteamVR still ending the old
session. If it happens again, keep the run log it prints.

`tools/container.sh test` runs the same tests in the build container (GPU on lavapipe; the XR and audio tests
print SKIPPED there).

## Live options (2026-11-24)
- `--layout single|dual`: one screen, or two Mac displays of 3840x2160 on two screens (ADR 0009). Two screens have
  their own size: `--dual-width-m` (1.25, the user's choice 2026-11-27) and `--dual-distance-m` (1.0).
- The stats panel starts left of the screens and moves like a screen (grip; stick click puts it back).

## Microphone to the Mac (2026-11-27, ADR 0010)
- Mac: the helper has its own repository, <https://github.com/zipleen/network-microphone> (next to this one,
  `../network-microphone`). Build and test: `./build.sh test` there. Install and use: its `README.md`.
- `crates/screenpane-mic/PROTOCOL.md` is a copy of the helper's file; copy it again when the protocol changes.
- Frame: the menu's **Mic** tab: switch, pair (Allow on the Mac, then type its code; a PIN saves the pairing), unlock,
  forget. The log lines start with `mic:`. The switch is saved as `mic`.
- Unit tests: `screenpane-mic` (protocol vectors of `PROTOCOL.md`, also on the Mac with
  `cargo test -p screenpane-mic`), `screenpane` `mic::` and `vault::`, `screenpane-ui` `mic_tab_*`.
- Without the headset: start a test helper on the Mac (`remote-mic-test serve --seconds 60`, which allows every
  request and prints the code), then on the Frame:
  `~/screenpane/target/release/examples/mic-client <mac> [--seconds 20] [--mic]` (build it with
  `cargo build --release -p screenpane-mic --example mic-client`; type the code). It sends a 440 Hz tone, or the
  microphone with `--mic`. On the Mac, `record-mic 5 out.wav` records the virtual microphone.
- Measured 2026-11-27, Frame to the Mac VM over Wi-Fi, tone: 30 s recorded with no lost frames and no gaps; in two
  16 s runs, 28 to 44 ms waiting in the helper's buffer and at most 34 ms between packets. One earlier run had 17
  short underruns in its first 5 s (cause unknown).
- 2026-12-10: pairing gave "No answer" after Allow. The Mac had two addresses in one network: asked at
  192.168.2.192, the helper answered from 192.168.2.190 (seen with a test PAIR_HELLO from an unconnected socket on
  the Frame), and the client's connected socket dropped it. Fixed on both sides: the client takes answers from any
  address with the helper's port (test `an_answer_from_another_address_counts`); Remote Mic 1.2 answers from the
  address it was asked at (its `serverTests`).
- The microphone itself gave only zeros with the headset not worn (SteamOS noise suppression, or the headset's own
  muting: unverified).
- User, headset on, 2026-11-28: connected, and **heard their own voice on the Frame** (the helper without its
  driver). Measured on the Mac during that session (`record-mic echo`): all of the Mac's sound carried the
  microphone (correlation 1.00, the same level), and the voice arrived.
- To check: the helper's driver version 2 ends the echo; Google Meet lists "Remote Microphone" and hears the voice;
  the delay by ear.

## Debugging the picture (2026-11-27)
- `--log FILTER` (or `log = FILTER` in `~/.config/screenpane/settings.conf`, for the launcher), tracing EnvFilter
  syntax. `info,pippin_core::session::media=debug` adds, per display and per second, what each tile did:
  `in` access units, `out` pictures, `irap` keyframes, `lost` (incomplete), `skip` (dropped while waiting for a
  keyframe), `fail` (decoder rejected), `dmg` (damaged pictures, shown), `back` (a picture older than the last
  one shown). Single events (lost packets, keyframe after N ms, damaged or out-of-order
  picture) are debug lines too.
- `--dump-hevc FILE`: every access unit each decoder gets, with an index (`FILE`, `<name>-display2.<ext>`), to
  replay a glitch offline (`replays_local_recordings` in `crates/screenpane-render/tests/pipeline.rs`). Private
  screen content: never in git.
- Display 2's metrics: `stats-<pid>-display2.jsonl` next to display 1's.
- Measurements (`--measure`, or Debug, Measurements: On; off by default, they cost a little CPU and a
  process start for `iw` twice a second): the Frame's own numbers, once a second while a Mac is connected, in
  `stats-<pid>-frame.jsonl` next to Mac 1's file, and the `xr frames` log line below. `t` is Unix time like pippin's lines, so a second with loss on a Mac lines up with what the Frame saw:
  XR loop frames, work time (p50/p95/max), screen textures given to SteamVR, CPU, Wi-Fi signal and rate, Wi-Fi
  packets received per second (`wifi_rx_pps`, all traffic), drops by the Wi-Fi driver (`wifi_drops_ps`) and by
  full UDP socket buffers (`udp_drops_ps`), beacon loss, tx retries and failures (counters since connected),
  and power: `battery_w` (out of the battery, measured by the gauge; negative while it charges), `usb_limit_w`
  (the USB-C port's negotiated limit, not a measurement), `power_w` (what the Frame uses: `battery_w`, only
  with nothing on USB-C, else null), `battery_pct`. From `/sys/class/power_supply`. Measure power with the
  battery bank unplugged.
- `--mac-fps-30` (or Debug, Mac frame rate: 30): the Macs send 30 pictures a second. A change in the menu
  starts new sessions (pippin changes the frame rate only with a new offer).
- The `xr frames` log line (once a second): loop frames; `work ms` = one loop without the frame-sync wait (over
  about 11 ms, the loop misses a 90 Hz frame), with the render thread's CPU time (less than the wall time: the
  thread waited or had no core); `sync wait ms`; `draw ms` (convert and submit) with its thread CPU time and its
  parts (wait for the previous GPU convert, plane copy, submit); `gpu ms`;
  `textures` (SteamVR `SetOverlayTexture` calls for the screens and their time); `place ms` (overlays and
  controllers).
- Network in the stats panel: bandwidth and packet loss per display, resends asked and arrived, the Wi-Fi
  receive rate, and packets dropped on the Frame (by the Wi-Fi driver, "rx drop misc"; by a full UDP socket
  buffer, `RcvbufErrors`). The summary says the Wi-Fi band, channel frequency, signal and rate (`iw`). With debug
  logs on, the log has a `Wi-Fi ...` line every 30 s.
- Menu, Debug tab (user, 2026-11-27: options in the menu, not on the command line): "Log: Detailed" sets the
  filter to `info,pippin_core::session::media=debug` at once (a reload layer) and saves it as `log`; "Normal"
  goes back to `info`. "Picture copy: Whole canvas" converts and copies the whole canvas for every update
  (before 2026-11-27), not only the changed tiles; saved as `full_canvas_copy` (also `--full-canvas-copy`). To
  compare GPU time ("gpu ms" in the log), or if screens flicker with old pictures. "After a loss: Smear" sets
  pippin's `after_loss` to `conceal` at once (both displays): a tile with a lost packet keeps decoding, damaged,
  until the keyframe, instead of freezing ("Freeze", `idr`, the default). Saved as `smear_after_loss`. The Mac
  does not resend lost video (ADR 0009, "Where video packets are lost").
- Two screens, Display tab: "Side angle" (ADR 0009). Around me = the arc; Flatter / Turn in = first screen in
  front, the second at that angle (0 flat, 90 a right angle).
- Undecryptable video packets: the detailed log counts them. They are RTCP sender reports on the video port, not
  resends (ADR 0009, fourth live test).
- The log says why the pointer is not drawn when that changes (`pointer not drawn: ...`).
- `--resolution 1280x720|1440x900|1920x1080|2560x1440` (points, default 1920x1080; also in the menu and in each
  profile). 2560x1440 has one pixel per point, the others two. One screen only (ADR 0014).
- `--reconnect on|off` (default on), `--audio on|off` (default on).
- `--stats-panel` (or menu Mac tab): graphs of the last minute next to the screens.
- Two screens: the log shows `encoder canvas 3840x2160 in 4 tiles`, `display 2 encoder canvas ...` (the Mac accepted
  both streams) and a canvas of 7680x2160. Lines of display 2's threads are marked `display2`.
- Saved settings: `~/.config/screenpane/settings.conf` (`--settings PATH`, `--no-settings`). Written when the app
  ends: screen size, distance and height, layout, resolution, keyboard layout, and the
  Mac's host and account name (never the password). Options you type win. So after one run,
  `tools/frame.sh run xr` alone connects to the same Mac with the same setup.
- Menu, bottom bar "Keyboard" (no physical keyboard): shows or hides the keyboard panel, its own layer below the
  screens (a Mac US keyboard, leaned back 30 degrees like a keyboard on a desk, 0.6 m wide). Aim at a key with the
  ray and pull the trigger; the keys go to the Mac the pointer was last on (the panel names it with 2 Macs). Shift,
  control, option and cmd are for the next key only; caps lock stays on until pressed again. The panel has its own
  "hide" key and stays when the menu closes; grip moves it like the stats panel, stick click puts it back. The
  setting is saved as `keyboard_panel` (`--keyboard-panel` starts with it shown). Test it: type, then cmd + a
  letter.
- In XR: the left controller's menu button opens the menu (`--menu-open` starts with it open);
  grip on a screen moves it; grip + stick up/down: farther/closer; grip + stick left/right: smaller/bigger;
  grip + stick click: back in front of you.

## Live options (2026-11-23)
- `--session share|separate`: share the console user's screen, or log in to your own session (pippin `Alt`).
- `--keyboard auto|off`, `--keyboard-layout pt --keyboard-variant mac` (any xkb layout), `--mouse-speed 2`.
  Ctrl+Alt+Super+Escape gives keyboards and mice back to SteamOS. Pair a keyboard with `bluetoothctl` first.

## Tests
- `tools/container.sh test` runs all tests in the build container. The GPU test uses Mesa lavapipe there
  (`mesa-vulkan-drivers`); on the Frame it uses the real GPU.
- Pipeline regression tests: `crates/screenpane-render/tests/pipeline.rs`. They decode the committed test
  streams in `fixtures/tiles-1080p/` (made by `tools/make-fixtures.sh`, synthetic, no screen content), convert
  them on the CPU and on the GPU, and check the known pattern. With no Vulkan device the GPU test prints
  `SKIPPED` and passes; set `SCREENPANE_REQUIRE_GPU=1` to make it fail instead.
- On the Frame (real decoder and GPU): sync the tree as `tools/frame.sh` does, then in `~/screenpane` run
  `SCREENPANE_REQUIRE_GPU=1 cargo test -p screenpane-render -p screenpane-decode -p screenpane-input`.
- Real streams: record with pippin's `PIPPIN_DUMP_HEVC=tests/recordings/<name>.hevc` (needs pippin's index change,
  branch `pr/dump-index`), then `cargo test -p screenpane-render --test pipeline -- --ignored`. Recordings are
  private screen content: they stay in `tests/` (not in git).
- `cargo test` runs pippin's unit tests only if we add them to the shim; not done yet.
- Test tools and raw results stay in `tests/` (local, not in git). Findings go to `docs/`.

## Mac on a USB cable (2026-11-28)
- In devkit mode SteamOS makes the Frame's USB-C port a USB network card (NCM, `usb-ncm-gadget@usb0`) with its
  own DHCP server (`usb-ncm-dnsmasq@usb0`, `/usr/share/deckard/usb-ncm-dnsmasq.sh`): the Frame is
  10.86.200.233/29, the computer on the cable gets 10.86.200.234. The link is USB 2.0 (`current_speed`
  high-speed). The Mac (host "zMini") took the address with no setup; ping 0.6 ms, 200 of 200 big pings, port
  5900 open.
- Bug (SteamOS, not ours): `adbd` on the same gadget aborts when the host does not speak ADB, and
  `usb-gadget.service` is `PartOf=adbd.service`, so each crash removes the network card; after a few restarts
  systemd gives up (`start-limit-hit`). Work-around until the next reboot:
  `sudo systemctl mask --runtime adbd.service adbd-pre.service && sudo systemctl reset-failed &&
  sudo systemctl restart usb-gadget-init usb-ncm-gadget@usb0 usb-gadget`.
- The Mac on the cable is the host, not a VM on it (a VM does not see the host's USB).
- For good (kept across reboots): `tools/frame-usb-network.sh` masks adbd in /etc and restarts the USB network;
  `tools/frame-usb-network.sh undo` goes back to the SteamOS default. Then plugging the cable is enough: the Mac
  takes 10.86.200.234 by DHCP with no setup on the Mac.
- ScreenPane: while `usb0` is up with 10.86.200.233/29, the Connect page shows "Use the Mac on the cable
  (10.86.200.234)" (it fills the Mac, and the account and options of a Mac saved with that address). When the
  session's Mac is reached by a wired link (`ip route get`), the stats panel marks the Wi-Fi charts "not used",
  and the log says `the Mac (...) is reached by a wired link`.
- First test over the cable (host Mac, one display, 2026-11-28, `run-20261128-110657.log`): no lost packet in
  6 minutes; 60 pictures/s per tile; decode avg 2.1-2.2 ms, worst 6 ms; XR at 90 frames/s every second.

## SteamVR overlay (ADR 0012)
- Build and run on the Frame as in "Build and run on the Frame". SteamVR must run first (the app is an overlay
  client). Sharpness test: in `~/screenpane` run
  `cargo run --release -p screenpane-openvr --example overlay-test -- --curve 0.3 --seconds 60`
  (`--curve 0` is flat). Unit tests: `cargo test -p screenpane-openvr` (also run in the container).
- Controllers (step 3): the app writes its action manifest and default bindings to
  `$XDG_DATA_HOME/screenpane/openvr/` (default `~/.local/share/screenpane/openvr/`) at each start. Default bindings
  exist for `frame_controller`, `oculus_touch` and `knuckles`. Frame: menu = left View or right Menu button, keyboard =
  right X or left D-pad right. Check the log for
  "controller actions are active" and `controller: device N, type "..."` for each hand.
- A game keeps its input only if the SteamVR developer setting "Experimental overlay input overrides" is on
  (SteamVR settings, developer section; `openvr.h`, near `k_nActionSetOverlayGlobalPriorityMin`). With it off, the
  high action set priority does nothing: the game and ScreenPane both get the controller input.
- Curved screens (step 4): menu, Screens tab, "Curve" (Flat / Slight / Around me), or `--curve 0..1`; saved as the
  app setting `curve`. Check that the pointer and the cursor lie on the curve. Not tested in XR.
- Not tested in XR yet: ray on a panel, the priority switch, the dashboard (`focused()` false while it is open).
- SteamVR keyboard (step 5), only with `--steamvr-keyboard`: the menu's Keyboard button shows or hides it (minimal mode, arrow keys)
  below the screens; typed text goes to the Mac the pointer was last on. While it is open the
  screens cannot be used. The default is our panel, which has cmd, control and option. The Connect page keeps its own keyboard.
- Check in the headset: the keyboard opens at the right place and lean, letters, capitals, symbols, Return, backspace
  and arrows reach the Mac, its Hide key sets the button to off, no cmd/ctrl/option keys. Not tested in XR.
- Dashboard tab (step 6): open the SteamVR dashboard; a "ScreenPane" tab with an icon must be there (if not, the log
  has "dashboard tab: ... going on without it"). Check in the headset: the page shows and its buttons react to the
  controller ray and trigger (the pointer dot sits on the ray); "Recentre" moves the screens in front of you;
  "Hide screens" hides every ScreenPane overlay and the label changes to "Show screens"; with the screens hidden a
  game has the controllers (ray, trigger, grip), and a key or mouse button that was held on the Mac is let go; the
  SteamVR keyboard closes; the Mac streams stay connected and "Show screens" brings the picture back at once (a
  keyframe is asked for); "Quit ScreenPane" ends the app. Also check that closing and opening the SteamVR keyboard
  at once keeps the menu's Keyboard button on. Not tested in XR.
