# Render path performance on the Frame (2026-12-10)

Source: the 2026-12-10 session with two Macs (`tests/logs-2026-12-10/`: `run-20261210-085257.log`, 23 min with
two displays of one Mac; `stats-10997*.jsonl`, about 50 min with two Macs, each at 3840x2160). The copy of
`run-20261210-091645.log` in `tests/` stops at 09:18: it was copied while the app still wrote it (the file on
the Frame is complete; 65 min with two Macs: loop p50 45/s, p5 34/s).

## What the logs say

| Measure | Value | Source |
|---|---|---|
| XR loop rate, idle (nothing drawn) | 90/s | `xr frames` lines |
| XR loop rate while pictures arrive | p50 48/s, p5 36/s (1324 of 1348 s under 85/s) | `xr frames`, 085257 log |
| Draw CPU (convert closure only) | p50 2.3 ms, p95 5.2 ms | `draw cpu ms` |
| GPU convert | p50 3.8 ms, p95 7.8 ms | `gpu ms` |
| Tile pictures decoded | 54-57/s per tile (Mac 1) | `tiles[].fps`, stats |
| Tile pictures shown | about 30-35/s per tile | `pictures/tile` |
| Decode per access unit | Mac 1 p50 2.9 ms; Mac mini p50 3.6 ms, p95 5.2 ms | `decode_avg_ms` |
| Decoder thread busy | p50 0.61 s/s (Mac 1), 0.44 s/s (Mac mini); up to 1.02 s/s | `decode_aus * decode_avg_ms` |
| Frozen time | 36 s (Mac 1), 120 s (Mac mini) in 50 min | `frozen_ms` |

Conclusions:

1. **The Frame is the limit now, but not because of decode.** The loop drops from 90/s to about 45/s (90/2):
   one loop takes more than one 11.1 ms compositor frame, so `WaitFrameSync` waits for the next one. Draw CPU
   and GPU are small, so the time is in work that the log does not time (see below). About 40% of the decoded
   pictures are never shown. The cursor overlay and the controller ray also update at about 45/s.
2. **Decode has room, but one thread per Mac decodes its 4 tiles one after the other.** 4 tiles x 3.6 ms
   (Mac mini, p95 5.2 ms) is 14-21 ms for one frame of all tiles: near or over the 16.7 ms of 60 fps. The
   decoder thread was full (over 0.8 s/s) for 138 s of the Mac mini's 50 min.
3. **Loss and frozen time are mostly network** (Wi-Fi "rx drop misc" stayed at 54-131 packets, no socket
   buffer warning). Seconds with loss are more frequent when the decoder is busy (Mac mini: 6% of seconds at
   low load, 60% at 0.6-0.8 s/s), but busy also means more bytes, so this does not prove a cause. The log does
   not have `RcvbufErrors` per second: add it to rule out drops in the Frame's own socket.

## Work in a drawn frame that is not timed

In `Xr::frame` (`crates/screenpane-openvr/src/xr.rs`) and the draw closure (`apps/screenpane/src/xr.rs`):

1. `conv.wait_idle()`: CPU waits for the previous convert.
2. `put_tile`: memcpy of the Y, Cb, Cr planes into the staging buffer on the render thread (6.3 MB per
   3840x544 tile).
3. `LayoutMover::move_image` after the draw: a separate submit and a **CPU wait for the GPU** (all the convert
   work, 3.8 ms p50). It is outside `draw cpu ms`. Each UI panel draw does the same wait.
4. `SetOverlayTexture` for **each screen overlay**, each with the **whole canvas** (7680x2160, 66 MB with two
   displays). Both overlays get the texture again when any tile changed. SteamVR copies the image (unverified
   how, and if the copy blocks the call).
5. Before the next draw, a second `move_image` (TRANSFER_SRC to COLOR_ATTACHMENT) with a CPU wait again.
6. The main thread is pinned to the same 6 fast cores as all decode threads (`pin_current_thread` in `main`
   is called on the render thread itself), with the same priority.

## What to change, in order

1. **Time the parts** (small change, do it first): add to the `xr frames` line the time in `WaitFrameSync`,
   the `move_image` waits, each `SetOverlayTexture`, the UI panels and the rest of the loop. Then the next
   steps can be measured one by one.
2. **No CPU wait for the GPU in the frame** (f1frame's biggest win, commit `c8c0d26` there): record the layout
   change to TRANSFER_SRC_OPTIMAL in the converter's own command buffer (no `move_image` submit and wait), and
   wait for the convert fence at the top of the next frame. SteamVR gets our queue in `VRVulkanTextureData_t`;
   that it orders its copy after our work on that queue is unverified: test for tearing.
3. **One image per screen, and give SteamVR only the screens that changed.** Now each overlay gets the whole
   canvas for any change. With one image per display (3840x2160), an idle Mac costs nothing, and SteamVR
   copies 33 MB, not 66 MB twice.
4. **Render thread before decode:** keep the render thread off the decode cores, or run decode at a lower
   priority (f1frame: decode at nice +5 removed the slow render frames, build 0231).
5. ~~One decoder per tile~~: **not possible.** A Mac's tiles are one coded sequence in one decoder (a picture
   of one tile references pictures of the other tiles, and keyframes come only on the base tile:
   `docs/m3-research.md`). The spike's 4 band decoders used independent test streams.
6. ~~Plane copy off the render thread~~: **not the cause.** Measured on the Frame (`tests/copy_bench.rs` in
   `screenpane-render`, 2026-12-10, while a session ran): copying 8 tiles (50 MB) into the staging buffer takes
   p50 3.4 ms on a fast core (uncached memory type 0), 2.5 ms with the cached type 1, 7.7-9.4 ms on a slow core.
   The slow draws (15-19 ms) are longer than that. The log now splits the draw (GPU wait, copy, submit) and
   shows the render thread's CPU time, to find the rest.

## Done (2026-12-10, steps 1-4)

- `xr frames` log line: `work ms` (one loop without the frame-sync wait), `sync wait ms`, `textures` (calls to
  `SetOverlayTexture` for the screens, and their time), `place ms`. Format: `docs/testing.md`.
- The converter writes each canvas column (Mac display) into its own image (`Converter::submit_columns`) and
  moves it to TRANSFER_SRC_OPTIMAL in the same submit. `Xr::frame` no longer calls `move_image` around the
  draw: no CPU wait for the GPU in a drawn frame. The convert fence is waited at the next draw (`wait_idle`).
- Each screen overlay shows its own column image. `SetOverlayTexture` is called only for a column that changed.
- pippin's threads start from a thread at nice +5 (`start_session`): the render loop (nice 0) gets the CPU first.
- Network: the Frame's numbers once a second in `stats-<pid>-frame.jsonl` (format: `docs/testing.md`).

To measure next: the same two-Mac session, compare `work ms`, the loop rate and `pictures/tile` with the
baseline above (two Macs, 65 min: loop p50 45/s, p5 34/s). Look for torn or old pictures (the runtime's copy
must come after our convert on the queue: unverified). Then steps 5 and 6.

## First measurement after steps 1-4 (2026-12-10, 10:45, two Macs, 279 s)

Source: `stats-31410-frame.jsonl` and the run's `xr frames` lines (Frame, `~/screenpane-perf`).

| Measure | Before (65 min) | After (279 s) |
|---|---|---|
| XR loop rate | p50 45/s, p5 34/s | p50 90/s, p5 63/s (54 s under 85/s) |
| Work per loop | not measured | p50 2.6 ms; p95 of the per-second p95 18 ms |
| GPU convert | p50 4.1 ms | p50 2.1 ms |
| SetOverlayTexture | not measured | 0.1 ms p50, 0.2-0.7 ms p95 per call |
| Pictures shown vs decoded | about 60% | the same counts (`pictures/tile` = decoder `out`) |
| ScreenPane CPU (share of all 8 cores) | not measured | p50 28%, p95 39% |
| Frame drops: Wi-Fi driver / UDP socket | - | p95 2/s / 0 |

- The loop now runs at 90/s most of the time, and every decoded picture is shown.
- Seconds under 85/s have `draw cpu ms` p95 of 15-19 ms: the plane copy on the render thread (step 6) when
  many tiles change (keyframes, all tiles at once). Unverified: time `put_tile` alone.
- The Frame dropped almost nothing (no UDP socket drops): the loss in this run (up to 38% on one tile in the
  first seconds) happened before the Frame, as in `docs/research.md` section 10.
- Torn pictures: not checked yet (ask the user).

## The same run after 10:54: the Wi-Fi link, not the Frame's CPU

Source: `stats-31410*.jsonl` (819 s) and `iw dev wlan0 link` at 10:59.
- From 10:54 the Wi-Fi receive rate fell from about 1650 to about 870 Mbit/s (one spatial stream: `EHT-NSS 1`,
  was 2), and the Frame's send rate was 34 Mbit/s (`40MHz EHT-MCS 0`, was about 2400). Signal stayed at -48 to
  -56 dBm. Cause unknown (interference, the access point, or the user's position; unverified).
- Both Macs lost packets in the same seconds (2-14 lost access units per tile per second on each), so the
  cause is on the common path (the Frame's Wi-Fi link or the access point). The Frame itself dropped almost
  nothing (UDP socket drops 0, driver drops at most 1-2/s).
- About every 5 s, `iw`'s received-packet counter did not move for a second (`wifi_rx_pps` 0) while pippin
  still counted video packets: the driver's station numbers were not updated. Unverified why.
- ScreenPane's CPU fell (0.4-46% of the Frame), the Frame was 68% idle: no CPU limit.
- Found on the way: libavcodec wrote every missing-reference error to stderr (190,000 lines in the
  terminal during the loss). Now quiet (`set_log_level(false)` in `main`).

## Power: four runs to find where it goes (to do)

The USB-C port's `current_now` is the negotiated limit (1.67 A at 12 V, the same value for 60 s while the
battery current changed from -4 to -13 W, 11:23, SteamVR only, battery bank plugged in). Only the battery gauge
measures. So: unplug the battery bank, turn on Debug, Measurements; then about 2 minutes each, with nothing else
changed (same place, same Wi-Fi, headset on):
1. SteamVR only: ScreenPane not running. Read power with
   `cat /sys/class/power_supply/max1720x_bat_7-36/{current,voltage}_now` (microamps, microvolts).
2. ScreenPane connected to both Macs, both screens still (no pictures sent).
3. Both Macs at 60 pictures a second (for example a video on each Mac).
4. The same with Debug, Mac frame rate: 30.

2 minus 1 is ScreenPane at rest; 3 minus 2 is decode and draw at 60/s; 4 shows what half the pictures save.

### First runs (11:25-11:29, battery bank plugged in all the time)

Source: `stats-40942*.jsonl`. The bank stayed plugged in, so the numbers are battery charge (negative) or
discharge (positive), not the Frame's use. If the bank gave the same power all the time (unverified), the
changes are the Frame's changes.

| Time | State | Battery W (median) | ScreenPane CPU (% of Frame) | Pictures/s per tile (Mac 1 / Mac 2) |
|---|---|---|---|---|
| 11:25:15 | ScreenPane open, no Mac | -5.8 | 1 | - |
| 11:25:30 | Mac 1 connected, screens "still" | -2.4 | 14 | 37 / - |
| 11:26:45-11:27:30 | both Macs, video on both | +4 to +6.5 | 55-60 | 50-55 / 60 |
| 11:28:15-11:29:00 | the same, "30 fps" chosen | +4 to +6 | 42-58 | 53 / 60 |

- From no Mac to two Macs with video: about 10-12 W more (if the bank's power was constant). ScreenPane's CPU
  (software decode) is the large part; the GPU convert is 2-5 ms a frame.
- "Still" screens are not still for the encoder: Mac 1 sent about 37 pictures/s per tile with nothing moving.
- The 30 fps choice reached pippin (its metrics say `fps 30`, and the offer is made from it), but both Macs
  still sent 50-60 pictures/s per tile. The Macs seem to ignore the 60 fps flag in High Performance mode
  (unverified: the flag in the sent offer was not checked on the wire).

### Render core (11:29-11:30 run, both Macs busy)

With `taskset -c 2-7`, the six decode threads and the render thread shared six cores. In busy seconds the
render thread's plane copy took 10-15 ms (4 ms when quiet) while its CPU time stayed at 5-6 ms, and the loop fell
to 71-80/s. Now the thread that starts a session takes the last CPU of the process's set out of its own set, so
pippin's threads (and libavcodec's, which inherit it) never use that CPU: the render loop always finds a free
fast core. `--decode-on-all-cores` turns it off. To check: the `session threads on CPUs` log line, and
`taskset -p <tid>` on a decode thread.

The first version (fcccfb9) also kept pippin's receive threads off the render core. With both Macs showing
video, the five decode cores were full, `video-rx` read the socket too late, and the Frame dropped 200-1100
packets/s from a full UDP socket buffer (`udp_drops_ps`; 0 before), with 20-50% loss, freezes and blocks
(11:40-11:42). Now the render loop gives the `*-rx` threads its own CPU set back once a second
(`free_receive_threads`); only the decoders stay off the render core.

### Power on battery alone (11:36-11:42, process 43326)

Source: `stats-43326-frame.jsonl`, `power_w` (battery gauge, nothing on USB-C).

| State | Frame power, median (p10-p90) | ScreenPane CPU (% of Frame) |
|---|---|---|
| ScreenPane open, no pictures | 7.6 W (6.9-9.4) | 1 |
| both Macs, screens quiet | 17.3 W (11.5-21.6) | 30 |
| both Macs, video on both | 20.4-22 W (14-25) | 52 |

The battery fell from 57% to 50% in about 6 minutes. Receiving and decoding pictures costs about 10 W, even
with quiet screens: the Macs still send 35-60 pictures/s (see below). The decode is the cost, so fewer
pictures to decode is the next large step.

Also seen: Mac 1's tiles 1-3 (below the menu bar) arrive at about 36 pictures/s even with nothing moving there;
tile 0 (menu bar with a stats app) at 4-10/s. Cause unknown.

## Can the GPU or the hardware decoder decode?

- Hardware decoder (`iris`, V4L2): **no**. It has no 4:4:4 output, and a 4:4:4 clip failed
  (`docs/spikes/decoder-spike.md`). Apple High Performance sends HEVC 4:4:4 only, and the client cannot ask for
  4:2:0 (`docs/research.md`, section 4).
- Vulkan Video decode: none listed on Turnip (Adreno 750) in the spike (unverified: the tool may be missing).
  Vulkan Video does not define HEVC 4:4:4 decode for most drivers either (unverified).
- A compute-shader HEVC decoder: not practical (the entropy decode is serial).
- The GPU already does the YUV to RGB conversion. The gain is in the steps above, not in moving decode.
