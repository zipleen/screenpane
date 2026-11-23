# Decoder spike: can the Frame decode Apple HP video?

The test tools (`tests/decoder/`) and raw results (`tests/results/`) are local only, not in git.
This file holds all findings.

Status: planned (2026-11-15). Tools ready in `tests/decoder/`. Stages 0 and 1 ran on the Frame on 2026-11-22 (raw data: `tests/results/2026-11-22-decoder-spike/`). See "Results".
Pinned re-run and 10 min soak done the same day. Stage 2: real stream at 1080p (pippin) and at 4K (ScreenPane M0) done 2026-11-23. Stage 3 not done. (Do not use rsync from the Mac: macOS openrsync misread the remote path and copied into a local folder
`tests/decoder/steamos@frame...`; scp also left nothing on the Frame. Use tar over ssh.)
Decision context: ADR 0001 (Apple protocol only).

## Question
Apple High Performance (HP) sends HEVC 4:4:4 (Rext). The Frame hardware decoder outputs 4:2:0 formats only
(`docs/research.md` section 5). So:
1. Does the Frame hardware decoder accept HEVC 4:4:4 at all? (Expected: no. Unverified.)
2. If not: how fast is **software** decode of HEVC 4:4:4 on the Frame CPU, at 1080p, 1440p and 2160p, 60 fps,
   with low latency?
3. How does Apple encode the stream: one picture or 4 bands, WPP or not, bitrate, IDR interval?
   This decides which threading works.

## Why threading is the key
libavcodec has two thread types for HEVC:
- **Frame threads**: decode several frames at the same time. Good throughput, but each thread adds about one frame
  of delay. Bad for a remote desktop.
- **Slice threads**: decode one frame on several cores. No added delay. For HEVC it works only when the stream has
  WPP (`entropy_coding_sync_enabled_flag`) or several slices.

rootshell-vnc shows that Apple has two profiles (`VideoStreamManager.swift:61`, `:1139`,
`CompoundHEVCDONReorderBuffer.swift`):
- "portable one-tile": the full desktop in one HEVC stream (default in rootshell-vnc).
- "tiled" (opt-in): 4 horizontal bands, each its own RTP source (SSRC), one shared decode order (DON).
  Apple leaves out bands that did not change. 4 bands = 4 decoders = 4 cores, with no added delay.

Reference numbers on the Mac (macOS VM on Apple silicon, CPU model not recorded, 4 threads, software decode of
the synthetic 2160p 4:4:4 clip, paced at 60 fps; `hevcbench`, 2026-11-15):

| Clip | Threads | p50 ms | p95 ms |
|---|---|---|---|
| 2160p, no WPP | 4 slice (only 1 can work) | 12.8 | 18.1 |
| 2160p, no WPP | 4 frame | 13.3 | 53.3 |
| 2160p, WPP | 4 slice | 6.3 | 10.3 |
| 2160p, WPP | 4 frame | 12.5 | 25.1 |
| one 3840×540 band | 1 | 3.4 | 5.1 |

The Frame's Cortex-A720 cores are slower than Apple-silicon performance cores (unverified by how much).

## Pass rules
Budget at 60 fps = 16.7 ms per frame. The XR app, network, SRTP and the GPU upload also need CPU.
- **Pass:** decode p95 ≤ 12 ms, and at most 4 cores busy, for 10 minutes without thermal throttling.
- **Partial pass:** passes at 30 fps (p95 ≤ 25 ms), or only at a lower resolution.

| Result | What we do |
|---|---|
| 2160p60 passes in the one-tile profile | Go. Default profile. |
| 2160p60 passes only with 4 bands | Go. Use the tiled profile (it exists in rootshell-vnc). |
| Passes only at 1440p or 1080p | HP up to that size. Ask the user if 4K at 30 fps, or 4K in Standard mode, is acceptable. |
| Fails at 1080p60 | Stop and rethink (for example GPU-compute decode). Ask the user. |

## Stage 0 — Frame facts (5 min)
`tests/decoder/frame_facts.sh` (read-only). It records:
- CPU cores, max clocks, governors.
- ffmpeg version and its HEVC decoders.
- V4L2 decoder formats and HEVC profile menu (`v4l2-ctl --list-formats-out-ext`, `--list-ctrls-menus`).
  If "Main 4:4:4" or a RExt profile is listed, question 1 may be "yes".
- Vulkan video extensions (`VK_KHR_video_decode_h265`). Turnip on Adreno 750 probably has none (unverified).
- Temperatures.

## Stage 1 — synthetic clips (about 1 hour)
1. On the Mac: `tests/decoder/make_clips.sh 10` (10 s at 60 fps; about 12 min of encoding).
   The source is a tall page of text in 3 columns (black, blue, red) and color bars, scrolling at 600 px/s
   (`render_page.swift`). Encoded with x265, `main444-8`, zerolatency, no B-frames, one IDR.
   Matrix: 1080p/1440p/2160p × WPP off/on; 2160p as 4 bands; a 2160p 4:2:0 control.
   Bitrates (15/25/50 Mb/s) are guesses until stage 2.
2. `tests/decoder/run_on_frame.sh` copies everything, runs stage 0, builds `hevcbench` on the Frame and runs:
   - software slice threads 1/2/4/6, frame threads 4, unpaced throughput — per clip;
   - the 4 bands in parallel, 1 thread each;
   - `hevc_v4l2m2m` on the 4:2:0 control and on 4:4:4.
3. Results go to `tests/results/<date>-decoder-spike/`. Write a summary table in this file.
4. Soak: run the best 2160p setting for 10 minutes (loop the clip) and watch the temperatures and p95.

`hevcbench` (`tests/decoder/hevcbench.c`) sends packets at the given rate (`--fps`) and measures each frame from
send to decoded. It prints p50/p95/p99/max and the output pixel format, and can write a CSV.

## Stage 2 — the real Apple stream (half a day)
Synthetic clips are not Apple's encoder. We must know the real stream.

Facts to get:
- profile, chroma, bit depth, coded size per mode (Match Client, 4K, two virtual displays);
- one-tile or 4 bands; WPP; number of slices; tiles flag;
- bitrate when idle, when scrolling, and with a full-screen video;
- IDR interval and what happens after loss.

Two ways (do 2a first, it is faster):
- **2a. Run pippin on the Frame** as a measuring tool. It is a Linux HP client with software decode
  (AGPL-3.0: we run it, we do not copy its code). Build with Rust on the Frame (aarch64 support unverified),
  connect to the Mac, use the 4K and scrolling cases, note CPU load and its stats. Check if it can dump the
  HEVC stream; if yes, run `ffmpeg -bsf:v trace_headers` and `hevcbench` on the dump.
- **2b. Dump the stream with rootshell-vnc** (MIT) from a small macOS command-line tool: connect in HP mode and
  write each access unit (Annex B) to a file before decode. Needs a second Apple-silicon Mac as the client, or a
  macOS VM on the same Mac (unverified that HP works from a VM). A local patch may be needed to reach the NAL units;
  the patch stays in the spike.

Then replay the dump on the Frame with `hevcbench` (same pass rules).

## Stage 3 — later, in the first XR app
Not part of this spike, but measure it soon: copy of a 2160p 4:4:4 frame (3 planes, 24.9 MB) into a Vulkan image
and a YCbCr→RGB shader, 60 times per second. The Frame has unified memory, so this is probably small
(unverified).

## Results of stages 0 and 1 (2026-11-22)
Raw data: `tests/results/2026-11-22-decoder-spike/`. Synthetic clips, software decode (libavcodec), paced at 60 fps,
threads not pinned to cores, 2 s per run (120 frames), no soak test yet.

Stage 0 facts:
- 8 cores: 2 x Cortex-A520 (max 2.27 GHz) and 6 x Cortex-A720 (max 2.96-3.15 GHz). `lscpu` printed one more group
  with no model name; the core count per group is as `lscpu` printed it. Governor: schedutil.
- Hardware decoder: `iris_driver` (`/dev/video-dec0`). Input: H264, HEVC, VP9. Output: NV12, NV21, AB24 and Qualcomm
  compressed formats. **No 4:4:4 output format.** The HEVC profile control menu was empty (no profile list).
- Vulkan video decode: nothing listed (the section is empty; the tool may not be installed - unverified).
- ffmpeg 7.0 with `hevc_v4l2m2m`. Temperatures stayed at 45-51 C (the runs were short).

Question 1 (hardware 4:4:4): **No.** `hevc_v4l2m2m` with a 4:4:4 clip failed with "capture buffer initialization
(Device or resource busy)". The 4:2:0 control returned 0 frames with no error message, so the hardware path is
**not yet proven even for 4:2:0**. Likely cause is how ffmpeg feeds the packets (unverified). Not needed for the
decision, since Apple HP is 4:4:4.

Question 2 (software decode), p95 in ms. "ok" = holds 60 fps. Pass rule is p95 <= 12 ms.

| Clip | 1 thr | 2 thr | 4 thr | 6 thr | 4 frame thr |
|---|---|---|---|---|---|
| 1080p, no WPP | 18.5 | 17.6 | 19.6 | 20.0 | 17.4 |
| 1080p, WPP | 18.1 | 13.8 | **8.7** | **7.6** | 25.8 |
| 1440p, no WPP | 28.6 (56 fps) | 27.0 | 28.3 (56 fps) | 32.3 (53 fps) | 32.2 (53 fps) |
| 1440p, WPP | 34.9 (51 fps) | 25.3 | 14.3 | 13.1 | 34.7 (48 fps) |
| 2160p, no WPP | 70.7 (29 fps) | 63.8 (30 fps) | 56.7 (30 fps) | 66.4 (28 fps) | 68.0 (29 fps) |
| 2160p, WPP | 63.6 (29 fps) | 37.4 (46 fps) | 25.7 | 18.6 | 57.9 (30 fps) |
| 2160p, 4 bands (4 x 1 thr, parallel) | 15.0 / 15.4 / 15.6 / 17.1 (all 60 fps; p50 6.4-7.3) | | | | |

Rows without "fps" held 60 fps. Slice threads help only with WPP (or bands); without WPP the Frame cannot
hold 2160p60 at all (about 30 fps).

Against the pass rules:
- **1080p60 with WPP: pass** (p95 8.7 ms on 4 threads, 7.6 on 6).
- 1440p60 with WPP: close (13-14 ms, 4-6 threads). 1440p without WPP: no.
- 2160p60: **no pass in any setup.** Best: WPP on 6 threads (p95 18.6 ms) or 4 bands (15-17 ms, 4 cores). Both hold
  60 fps on average but miss the 12 ms rule. They meet the 30 fps rule (p95 <= 25 ms) only in the 6-thread WPP case.
  Without WPP or bands: fail even at 30 fps.
- 1080p60 without WPP: p95 about 18 ms (partial: fine at 30 fps).

So the decision table row is "passes only at 1440p or 1080p", and only if Apple's stream has WPP, slices or
bands. Stage 2 decides this. Whether Apple uses WPP is unknown (unverified).

Caveats of the first run: threads were not pinned (the 2 slow A520 cores took work and caused the p99 tails of
30-130 ms); the clips are short. The pinned run below replaces the 2160p conclusions above.

### Pinned run and soak (2026-11-22)
Cores (`cpu_capacity`): cpu0-1 = A520 (216), cpu2-6 = A720 (855/803), cpu7 = prime core (1024). Pinned with
`taskset` to the fast cores 2-7. Each run plays the clip 10 times (20 s). Raw data: `stage1-pinned.txt`,
`stage1-soak.txt`. Scripts: `tests/decoder/pinned_matrix.sh`, `soak.sh`. p95 in ms, all runs held 60 fps unless noted.

| Clip | 2 thr (cpu2-3) | 4 thr (cpu2-5) | 6 thr (cpu2-7) |
|---|---|---|---|
| 1080p, WPP | 8.4 | 7.6 | 7.4 |
| 1440p, WPP | 13.6 | **9.8** | **9.2** |
| 2160p, WPP | 21.8 (59.6 fps) | 12.5 | **11.4** |
| 2160p, no WPP | 40 (34 fps) | 58 (30 fps) | 59 (31 fps) |
| 2160p, 4 bands, 1 core each (cpu 2,3,4,7) | p95 9.2 / 12.4 / 10.8 / 10.2 (p50 6.8-7.8, max 17-29) | | |

Pinning cut the 2160p WPP p95 from 25.7 to 12.5 ms (4 threads) and 4-band p95 from 15-17 to 9-12 ms.

Soak: 10 minutes at 60 fps, 36000 frames per stream, p95 printed every minute.
- **A: 2160p as 4 bands**, 4 processes, 1 core each. Overall p95: 9.4 / 12.5 / 10.8 / 10.0 ms (p99 11-18, max 18-30).
- **B: 2160p WPP**, 4 slice threads on cpu2-5. Overall p50 10.1, p95 12.55, p99 21.4, max 45.8 ms.
- No drift: p95 is the same in every 1-minute window (A: within 0.1 ms per band; B: 12.5-12.6 ms).
  No dropped frames (36000/36000).
- Thermal: the hottest thermal zone reached 79 C in the first 2 minutes, then 65-76 C. The fast cores stayed at
  2.9-3.15 GHz (checked every 30 s); the clocks of cpu5/6 and cpu7 changed from sample to sample, which I read as the scheduler,
  not as throttling (unverified: the thermal limit of the SoC is not known; the zone names were not mapped).
  The soak ran with nothing else on the Frame (no XR app, no network, no GPU work).

Conclusion (software decode, pinned to fast cores, synthetic clips):
- **2160p60 4:4:4 works on the Frame CPU only if the stream has WPP or comes as bands.** Without them, it is about
  30 fps at best.
- 4 bands: p95 <= 12.5 ms on 4 cores. Close to the pass rule (12 ms), with margin in 3 of 4 bands.
  WPP on 4 threads: p95 12.55 ms. Both are at the edge of the rule, not clearly under it.
  1440p60 with WPP passes (9.8 ms, 4 threads). 1080p60 with WPP passes (7.6 ms).
- The rest of the system (XR app, network, SRTP, GPU upload, Apple's real bitrates) will use CPU too, so there
  is little room. Stage 2 and 3 must confirm.
- Pinning must be done by the app: put decode threads on cpu2-7 and keep them off cpu0-1. Whether a normal
  Android/Linux XR app can set affinity on the Frame is unverified.

Next:
1. Stage 2 (real Apple stream): does Apple use WPP / slices / bands? This is now the main open question.
2. Measure with a realistic load (Stage 3: copy to Vulkan + the YCbCr->RGB shader) at the same time.
3. Fix the 4:2:0 hardware test (optional).

## Results of stage 2, first run (2026-11-23)
Tool: pippin (AGPL, run only; built on the Frame, software decoder, pinned to cpu2-7, 4 decode threads).
Server: a real Mac (Mac mini, framebuffer 5120x2880) over Wi-Fi (the Frame was on wlan0). Raw data:
`stage2-pippin-stats-default.jsonl` (1 line per second, 115 s) and `stage2-pippin-run-default-headers.log`.
Only one run so far: canvas **1920x1080** (pippin's window size); not yet 4K; I did not record what was on the
Mac screen (unverified: idle, scrolling or video).

Facts about Apple's stream:
- **4 tiles** per frame, 4 RTP sources (SSRCs), pippin asks for them ("encoder canvas 1920x1080 in 4 tiles").
  So the client can choose the tiled profile (pippin's offer; macOS honored it).
- **WPP is on**: every PPS says `tiles=false wavefront=true`. One slice per access unit.
  (This is the "WPP" case of stage 1, so slice threads work. It answers the main open question.)
- Bitrate at 1080p: mean 3.0 Mb/s, p95 7.8, max 13.7 Mb/s (UDP payload). Keyframes up to 124 KB.
- Tile frame rate up to 60 fps; 4:4:4 as expected (the software decoder output Planar 3 x 1920x1080).
- Decode time per access unit: mean 1.2 ms, worst 10.7 ms; decoder busy 6-16%. Fine at 1080p.

Network (the real risk):
- The Mac did **not retransmit** lost packets: 59 NACKs, none filled; pippin gave up after 20 holds
  ("the host isn't retransmitting").
- 20 keyframe requests caused by gaps. Picture frozen 11.3 s out of 115 s (about 10%). Loss per tile was 0-3% on Wi-Fi.
  So Wi-Fi quality will matter more than decode speed. Not tested: wired or Wi-Fi 6E/7 close to the router, `--after-loss conceal`.

What it means: decode at 1080p is easy. Stage 1 (synthetic, WPP clip) says 2160p with WPP is at the limit
(p95 12.5 ms) in one stream; with 4 tiles of Apple's stream it should be near the 4-band numbers (p95 9-12.5 ms).
Still to do: run pippin at 4K (`--size`, `--render-scale`) and read `decode_avg_ms` / `decode_worst_ms`.

### 4K attempts with pippin (2026-11-23): canvas stayed 1080p
Two runs asked for 4K: `4k` (`--size 1920x1080 --scale 2`, 55 s) and `4k2` (`--size 3840x2160 --scale 2`, 22 s).
Both logs say `canvas 1920x1080` ("display layout: 960x540 points, 1920x1080 pixels"). Pippin sizes the canvas from the
window's physical pixels; the Frame's desktop output is 1920x1080 (gamescope `--output-width 1920 --output-height 1080`),
and the window did not get larger. `--render-scale` accepts only 1 or 0.5. So **4K cannot be measured with pippin
in a Frame window.** (An earlier version of this note said the first run lasted 2 s with no stats: wrong. I read the log too early.)
Raw data: `stage2-pippin-stats-4k.jsonl`, `stage2-pippin-stats-4k2.jsonl`.

All three real-stream runs at 1080p, 4 tiles, WPP:

| Run | Length | Mb/s mean / p95 / max | Decode per AU, mean / worst | Frozen |
|---|---|---|---|---|
| default | 115 s | 3.0 / 7.8 / 13.7 | 1.17 / 10.7 ms | 11.3 s |
| 4k | 55 s | 1.3 / 4.4 / 13.3 | 0.78 / 7.0 ms | 0.3 s |
| 4k2 | 22 s | 3.4 / 18.5 / 19.9 | 0.92 / 8.9 ms | 1.5 s |

Frozen time varied a lot between runs (0.3 s to 11.3 s), so Wi-Fi quality is variable, not constant 10%.
The 4k2 log also shows "undecryptable video packets" (1, 2, 4, 8, 16 per second in a growing pattern; cause unknown).

Input: in the first run the pointer hover showed on the Mac, but clicks and keys did nothing (user report). Pippin
handles mouse and keyboard window events but no touch events (`grep` of its UI code); the Frame may deliver
controller clicks as touch (gamescope `--default-touch-mode 4`) - a guess, unverified. A real app must handle input itself.

## Real 4K stream with ScreenPane M0 (2026-11-23)
`apps/screenpane` (M0, headless: no window, so no 1080p limit) asked for 1920x1080 points at 2x. Binary built in the
build container, run on the Frame pinned to cpu2-7, software decoder, 4 threads; Mac over Wi-Fi; 40 s session.
Raw data: `tests/results/2026-11-23-m0/m0-4k.jsonl` (local).

- **Canvas 3840x2160 in 4 tiles**, each tile 3840x544 (4 x 544 = 2176: padded rows), 4:4:4 Planar, WPP on.
- Host send rate (`max_tile_fps`): 36-45 pictures/s per tile; tile 0 (top band) 12-30. The Mac sends a picture only
  when that band changes, so this depends on the screen content (what was on screen: not recorded).
- The Frame decoded all that arrived (`presented_fps` about equal to the host rate).
- Decode time per tile access unit: mean 2.8 ms (per-second averages 2.5-3.6), worst 21.3 ms. 133 access units/s.
  If the 4 tiles are decoded one after another, a full frame takes about 4 x 2.8 = 11 ms (unverified: how pippin
  schedules tiles). Parallel tile decode (`screenpane-decode`) should cut that.
- Bitrate: mean 6.7 Mb/s, max 17.6 Mb/s. Frozen 0.87 s in 40 s; 63 NACKs, none answered.
- The session ended after about 40 s with "Connection to ... lost" (cause unknown: Wi-Fi or the Mac).

Answer to the spike question: **the Frame CPU can decode Apple's real 4K HP stream**, with margin at the rates the
Mac sent. Not yet tested: a steady 60 fps source (full-screen video), a long session, and decode time with the XR
renderer running at the same time.

## Open items
- Exact CPU speed ratio Frame vs Apple silicon (stage 1 answers it).
- Whether macOS lets the client choose the tiled profile, and when (read rootshell-vnc `AppleMediaNegotiation.swift`).
