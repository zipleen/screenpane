# 0009 Two screens: two Mac displays, two video streams

Status: built 2026-11-27, to test live. Replaces the way of ADR 0006 (one canvas, asked for after connect).
User, 2026-11-27: the two screens "split the image in half" and are "a huge wall"; they should be "more like 2 32"
screens". The user made two displays work in another project (shellhop, `../shellhop/docs/vnc-two-displays.md`).

## Context
- What we sent before (pippin 7774240, after rootshell-vnc): two display records with the x position at 0x92 and
  7 + index at 0x96, the dynamic resolution flag set, sent after the video had started. The Mac kept one display
  and one stream, so the app cut one 4K picture into two panels.
- What Apple's Screen Sharing sends (shellhop doc, from the unified logs of the viewer and of screensharingd,
  macOS 27, 2026-11-27): right after login and before SetEncodings, command 29 with two records of 296 bytes,
  display flags 0, maximum 3840x2160, native and preferred mode index 0 (the fields at 0x92 and 0x94), rotations 7
  (0x96), the same 5 modes as pippin. The Mac makes the displays (about 2 s), then offers two video streams on UDP
  5901 and 5902. The 0x1c offer has a second video section (length at offset 14, then its two keys and offer).
  Framebuffer 7680x2160. Each stream is 30 or 60 fps, up to about 60 Mbps.
- Apple's viewer never resizes two virtual displays; the user changes them in the Mac's System Settings.
- rootshell-vnc (MIT) sends each display's RTCP on that display's own UDP port.

## Decision
- pippin (branch `screenpane`, three commits for upstream): display records as Apple's (bd4d54f), a second video
  offer (84621dd), and `Session::start_displays(cfg, display, 2, sink)` with a second stream on port + 2: its own
  receive, decode and feedback threads and frame store (`Session::display_frames(1)`) (8b64bf8). Since 2026-12-08
  one commit on branch `upstream-ready`, and `Config::two_displays` in place of `start_displays` (ADR 0007).
- App: `--layout dual` starts the session with two displays of 3840x2160 (no dynamic resolution, no resize).
  Changing one/two screens starts a new session. Display 2's tiles go into a second column of the canvas
  (`CanvasLayout::columns`): the canvas is 7680x2160, the same as the Mac's framebuffer, so pointer positions need
  no change. Each panel shows one display.
- Size: two screens have their own width and distance (`--dual-width-m`, `--dual-distance-m`; saved as
  `dual_width_m`, `dual_distance_m`). One screen keeps its own. Defaults 1.25 m and 1.0 m (user, 2026-11-27:
  "1.25m looks ok and 1m distance"; 0.72 m, a 32-inch monitor, was too small).

## Consequences
- Twice the decode work: two HEVC decoders, 8 tile pictures per frame time. Not measured on the Frame yet.
- We assume display 2 is to the right of display 1 (the Mac's default). If the user moves it in System Settings,
  the panels and the pointer do not follow (unverified what the Mac sends then).
- Two screens need High Performance (UDP to 5900-5902).
- Not tested yet with a Mac: whether the Mac accepts the second offer, and whether RTCP on port 5902 is right for
  stream 2 (pippin sends stream 1's RTCP to 5900).

## First live test (2026-11-27, Mac mini, macOS 27)
- Two displays work: two video answers (3840x2160 in 4 tiles each), canvas 7680x2160, one display per panel.
- The Mac sends about 20-23 pictures/s per tile (30 fps max: Apple's server says "encoder support 60FPS 0" with
  two displays, shellhop doc). Tile 0 (the top) gets fewer (about 15/s): sent less, not lost.
- The user sees "3 good frames, then 1 from before". Seen in the log: `Could not find ref with POC n` from the
  decoder (16 times in 6 minutes), 419 NACKs with no retransmission arriving (`nacked_arrived` 0), keyframes
  after gaps. Cause not known yet: diagnostics added (`docs/testing.md`, "Debugging the picture").

## Second live test (2026-11-27, 11:52, debug log on)
Source: `run-20261127-115237.log` on the Frame (3 minutes, per-tile debug lines), `/proc/net/snmp`.
- No decode errors: 0 damaged pictures, 0 pictures out of order ("back 0"), 0 decoder failures.
- The Frame drops no packets: UDP `RcvbufErrors` 0, socket `drops` 0. About 1,500 packets/s.
- Packets are lost before the Frame (Wi-Fi or Mac): 95 losses in 3 minutes, display 2 about 4 times more than
  display 1 (78 to 17). NACKs are sent, but no retransmission is used, so each loss stops that tile until the
  next keyframe: median 44 ms, 10% over 255 ms, worst 3.2 s. The other tiles keep moving: that tile looks old.
- Display 1 shows about 29 frames/s, display 2 about 20 (tiles of one frame arrive further apart: held 16 ms
  against 10 ms). Once, display 2 got nothing for about 1.5 s and then 100 pictures at once (75 skipped).
- The GPU is too slow for 90 Hz when both screens change: GPU time per XR frame is 11-14 ms (budget 11.1 ms), so
  the XR rate drops to 77-85 frames/s (SteamVR shows "slow frames"). With one screen changing it is 7-8 ms.
  Cause: the converter turns the whole 7680x2160 canvas into RGBA and copies all of it to the panel image for
  every update, also when only one tile changed (`screenpane-render`, `Converter::submit`).
- Curtain: on (the default) blanks the Mac's own display, seen in this test. Changing it in the menu during a
  session seems to do nothing; it takes effect at the next connect (user report, unverified why).
- Fix (same day): the converter converts only the tiles that changed, and copies into each swapchain image only
  the tiles that image does not have yet (`screenpane-render`; test `gpu_partial_updates_reach_every_target`).
  It assumes the runtime keeps a swapchain image's contents between uses (unverified for SteamVR; if screens
  flicker with old pictures, `--full-canvas-copy` is the old way). Effect on the Frame: not measured yet.
- Wi-Fi (user's access point page and `iw dev wlan0 link`, 2026-11-27): the Frame is on 5 GHz, channel 36
  (5180 MHz, 80 MHz wide), signal -48 to -55 dBm, receive rate 720 Mbit/s to 1.2 Gbit/s, not on 6 GHz.
  `rx drop misc` was 845 since connected. The stats panel now shows the link and drops (`docs/testing.md`).

## Third live test (2026-11-27, 12:07, changed tiles only)
Source: `run-20261127-120725.log`, `stats-11592*.jsonl`.
- GPU time per update 4-5 ms (was 11-14); the XR loop holds 90 frames/s almost all the time.
- The user still sees jank. In the stream: display 1 about 30 pictures/s, display 2 about 20; RTP jitter about
  25 ms per tile at 30 pictures/s (one picture is 33 ms), so pictures arrive unevenly and are shown for 2 or 4
  XR frames instead of 3. Losses: 35 in 2 minutes, keyframe after median 38 ms, worst 1.2 s. No resend arrived
  (`nacked_arrived` 0) while pippin counted hundreds of undecryptable video packets: pippin now logs what they
  are.
- Changing the Mac's mode from 1920x1080 at 2x to 3840x2160 at 1x (same pixels) stopped the video: pippin
  re-offered the media session only when the pixels changed. Fixed in pippin 7e2befe (points count too).

## Displays of different sizes (2026-11-27)
- The user set display 1 to another mode on the Mac (2624x1696 pixels) while display 2 stayed 3840x2160. The
  app stopped: it took one tile size for both columns (`tile 5 plane 0 is 3840x544, expected 2624x432`), and
  the next start failed to make a 5248x2160 swapchain while the old one was alive (SteamVR: "the runtime
  supports no more of the requested resource"). The Mac keeps the mode, so every login failed.
- Now: pippin `Session::display_canvas(i)` (c06cf23) gives each display's size and tile count from the Mac's
  answers; the canvas has one column per display, each its own size (`screenpane-render` `Column`), as wide as
  both and as high as the higher one; each panel shows its own column and keeps that display's aspect
  (`Layout::surface_regions`). The old swapchain is freed before a new one is made. A picture of an unexpected
  size is skipped with a warning, not fatal.
- Assumed: display 2 is right of display 1, both top-aligned in the Mac's coordinates (pointer). Unverified;
  pippin now logs where the Mac puts each display (`display 0x..: at x,y size wxh`, debug).
- Freezes of about 3 s, about once a minute: a loss, a keyframe request the Mac did not answer, and the next
  request only from the 3 s stall check. pippin (this branch) now asks again every 500 ms while it waits.

## Fourth live test (2026-11-28, one display)
Source: `run-20261128-021043.log` (detailed log), `top` and `/proc/stat` on the Frame during the stream.
- CPU: the whole Frame about 39%, the busiest core about 50%, all cores at full clock. ScreenPane about 200% of
  one core, mostly the 4 decoder threads (20-40% each). The stats panel showed ScreenPane in "% of one core", so
  it was always above the 90% line. Now it is a share of the whole Frame, like the "Frame" line.
- Decode: avg 2.2-2.6 ms, worst 5.5-8.3 ms per picture; busy 25-50%.
- The undecryptable video packets are not resends: all are 78 bytes, first byte 0x81 and "pt 72" (second byte
  0xC8 = 200), so they are RTCP sender reports on the video port, about one per second, each with another
  SSRC. They do not cause the losses. Why resends do not arrive is still open.
- Losses: 92 in about 5 minutes; keyframe after median 30 ms, worst 1.4 s. pippin asked again for a keyframe
  20 times (`still waiting for a keyframe`); no 3 s freeze.

## Where video packets are lost (2026-11-28)
Source: two `tcpdump` captures at the same time (headers only, 64 bytes; in `tests/loss/`, not in git), compared
by RTP SSRC and sequence number with `tests/loss/compare.py`; `run-20261128-021043.log`.
- The Mac (192.168.2.185) is a macOS virtual machine (`hw.model` VirtualMac2,1). Its virtual network card goes
  through the host Mac, which is on Wi-Fi (user), then the access point, then Wi-Fi to the Frame.
- In 83 s the Mac sent 67160 video packets; 420 (0.63%) did not reach the Frame's `wlan0`. Losses come in
  bursts: 20 bursts, the largest about 380 packets in less than 1 s.
- Not the Frame's Wi-Fi driver: "rx drop misc" rose by 6 in the 30 s around the largest burst. Not the Frame's
  UDP buffer (`RcvbufErrors` 0). So the packets were lost before the Frame: on the host Mac's Wi-Fi, the
  access point, or the air to the Frame. Which one is still open.
- The Mac sent no packet again (no repeated sequence number, no extra SSRC), while pippin sent 249 NACKs for
  the largest burst. pippin's README also says Apple's protocol does not retransmit video. Resends cannot
  hide losses; only fewer losses, or concealment (pippin `AfterLoss::Conceal`), can.
- The Frame is on 5 GHz (5180 MHz, channel 36), but its Wi-Fi supports 6 GHz (`iw phy`: band 4, 5955 MHz and
  up; regulatory domain PT). Its receive rate changed between MCS 4 and 9, 1 and 2 streams, every 30 s.

## Side angle and a display mode the Mac keeps (2026-11-28)
- Menu, Display tab, two screens: "Side angle". "Around me" is the arc (both screens face the user, the arc's
  middle in front; with 1.8 m screens at 1.5 m the angle between them is about 62 degrees). "Flatter" and
  "Turn in" (10 degrees a press, 0 to 90) switch to a hinge: the first screen in front, the second joined at
  its right edge and turned toward the user by that angle (`Layout::side_angle_deg`). Saved as
  `side_angle_deg` (a number, or `arc`).
- With two displays on the host Mac (over the USB cable) display 1 came as 2624x1696 at 1x (log: `video
  answers: 2624x1696/4, 3840x2160/4`, `4544x1696 points`) though we asked for 3840x2160 (1920x1080 points) for
  both. This is the mode the user chose for display 1 in an earlier two-display session; the Mac kept it for
  that set of displays (unverified how macOS keys it). With two displays the Mac does not take sizes from us
  mid-session (pippin: Apple's viewer never resizes two virtual displays), so choose display 1's size again in
  the Mac's Displays settings.
