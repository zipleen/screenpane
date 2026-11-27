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
  receive, decode and feedback threads and frame store (`Session::display_frames(1)`) (8b64bf8).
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
