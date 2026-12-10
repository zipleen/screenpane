# Research — first pass (2026-11-15)

Goal: control the Mac from the Steam Frame, as visionOS "Mac Virtual Display" does. High Performance (HP) mode,
low latency, a resolution the user selects (up to the native 4K), crisp text. Later: two virtual screens.

Rule: every fact has a source. "Unverified" marks a claim with no test or no primary source.
"Estimate" marks my own calculation.

## 1. Summary

1. Three open-source apps already put a Mac screen in the Frame. None does all of our goals.
   [Sideframe](https://github.com/Wurby/sideframe) is the nearest one (MIT, HEVC, V4L2 hardware decode, Vulkan).
   Test it on the Frame before we write code.
2. Apple's HP stream is **HEVC 4:4:4** (RExt). Three independent clients say so (pippin, iShareScreen, and
   rootshell-vnc `HEVCDecoder.swift:190`). The Frame hardware decoder outputs only NV12/NV21/Q08C/RGBA
   (f1frame recon). That is 4:2:0 output. So a native Apple-HP client on the Frame very probably must decode
   in **software** (unverified; see section 5). This is the largest risk of the project.
3. rootshell-vnc (used in ../shellhop) is MIT. Its protocol, auth and crypto code is portable to Linux.
   Its video, audio and UI code is Apple-only. It is a good **reference** or **port source**, not a drop-in library.
4. The f1frame quad-layer method gives crisp panels: the SteamVR compositor samples an OpenXR quad layer once,
   at display resolution. We have one screen, so the 16-layer limit is no problem.
5. "Native 4K" is more pixels than the Frame can show for a normal-size screen (estimate in section 6).
   Crispness depends on pixels per degree, chroma (4:4:4 vs 4:2:0) and sampling — not only on stream size.

## 2. Existing Steam Frame apps

| App | What it does | Transport / codec | Headset side | Resolution / virtual displays | License | Source |
|---|---|---|---|---|---|---|
| **Sideframe** | Mac desktop as a SteamVR dashboard tab | Own Mac app: ScreenCaptureKit, VideoToolbox HEVC, encrypted UDP (ChaCha20-Poly1305), loss repair | V4L2 hardware decode, dmabuf, Vulkan, OpenVR dashboard tab | Main display only. No virtual displays. 30/60 fps, `--scale`. No latency numbers | MIT | [repo](https://github.com/Wurby/sideframe) |
| **Frame Control** (saphid) | Manages the Frame from a Mac; "Mac in the headset" shows Mac windows or screens as panels | ScreenCaptureKit, VideoToolbox **H.264**, WebSocket over `ssh -R` (USB-C network when plugged in) | Chromium + WebCodecs; each window tagged `STEAM_GAME` so Steam gives it a panel | HiDPI **virtual displays** per window. Adaptive 60/45/30 fps, 75 %/50 % size | not stated on the PR page (unverified) | [PR #22](https://github.com/saphid/frame-control/pull/22), [repo](https://github.com/saphid/frame-control) |
| **Frametop** | A desktop (Plasma in a small Wayland compositor) that runs on the Frame | Remote displays with **Sunshine** protocol; Frame decodes in hardware | Each screen is a zero-copy SteamVR overlay | Mac: physical monitors only (virtual monitors listed only for Windows/Linux) | MIT | [site](https://frametop.github.io/frametop/) |
| Valve Developer Mode | Linux desktop of the Frame over xrdp/VNC | — | — | Other direction (into the Frame) | — | [Valve docs](https://partner.steamgames.com/doc/steamhardware/steamframe/debugging) |

Measured latency in Frame Control PR #22 (real Frame, headset not worn): content p50/p95 10.5/16.7 ms; input
29.6/36.3 ms; click-to-drawn 17 ms on USB-C, 27 ms on Wi-Fi. This is a useful target for us.

What none of them does (from the pages above):
- Apple HP protocol on the Frame (no Mac app needed, macOS makes the virtual displays).
- A user-selected stream resolution up to 4K with a sharp OpenXR quad layer.
- Two virtual screens from a Mac.

Conclusion: no app does the full job. Sideframe is close in architecture. Do not start from zero without
trying it.

## 3. Apple HP clients outside Apple platforms

All are reverse-engineered. Apple publishes no HP spec ([LibVNC issue 696](https://github.com/LibVNC/libvncserver/issues/696)).

| Client | Language | License (for us) | Notes | Source |
|---|---|---|---|---|
| rootshell-vnc 0.1.9 | Swift | MIT — **usable** | Used by ../shellhop. HP, Standard, Full Quality, virtual displays, audio | [repo](https://github.com/kitknox/rootshell-vnc) |
| pippin | Rust | AGPL-3.0 — we build on it (ADR 0003) | Linux. HEVC 4:4:4 "exclusively". CUDA/VA-API/software decode. No HW 4:4:4 on AMD. UDP 5900+5901, IPv4. No retransmit of lost video: loss stalls until next keyframe (`--after-loss conceal`) | [repo](https://github.com/jonesy827/pippin) |
| iShareScreen | Python | AGPL-3.0 — read only | "HEVC RExt 4:4:4 over UDP/SRTP". Raspberry Pi profile. Per-tile fps | [repo](https://github.com/jiong-han/iShareScreen) |
| open-screen-sharing | Swift/Go/Kotlin | GPL-3.0 — read only | iOS/macOS client | [repo](https://github.com/nekohasekai/open-screen-sharing) |
| sharelinux | GTK 4 | GPL (fork of the above) — read only | VA-API HEVC, HDR, sound | [repo](https://github.com/lucid-fabrics/sharelinux) |
| openssc | — | not checked | Linux/Wayland target | [repo](https://github.com/tai/openssc) |

HP needs an Apple-silicon Mac with macOS 14 or later, and a direct UDP path (pippin README; shellhop `docs/vnc.md`).

## 4. rootshell-vnc (../shellhop) for a Linux client

Read in `../shellhop/Build/SourcePackages/checkouts/rootshell-vnc` (commit eceb0fe, 2026-11-02). 111 Swift files.

| Module | Job | Apple-only parts | Linux path |
|---|---|---|---|
| `RFBProtocol` | RFB types, messages, state machine, Raw/CopyRect/Zlib/ZRLE, Apple display configuration | none (Foundation + zlib) | Builds with Swift on Linux (unverified, not built yet) |
| `RFBTransport` | TCP/UDP, Apple SRP/DH/RSA auth, AES, ChaCha20, SRTP/SRTCP, HP media negotiation (`TransportSession.swift`, 6973 lines) | CommonCrypto (AES CBC/ECB/CTR, DES, MD5), CryptoKit (ChaChaPoly), Security (RSA `SecKeyCreateEncryptedData`), Network (`NWConnection`) | swift-crypto / BoringSSL for crypto; `PosixUDPChannel.swift` already exists; SwiftNIO for TCP |
| `RFBRendering` | VideoToolbox HEVC, Adaptive DCT, cursor, audio | VideoToolbox, CoreVideo, CoreMedia, AVFoundation | Replace: libavcodec (software 4:4:4) or V4L2; own audio |
| `rootshellVNC` | SwiftUI views, input, session API | SwiftUI, UIKit, AppKit | Replace with the OpenXR app |

Two ways to use it:
- **A. Swift on the Frame.** Port `RFBProtocol` + `RFBTransport` to Linux aarch64 Swift and call them from the
  C++ OpenXR app (or write the app in Swift with C interop). Less protocol work, but a Swift toolchain on SteamOS
  (unverified that it runs well there).
- **B. C++ port.** Translate the protocol and crypto (MIT, keep the copyright notice) into the f1frame-style C++
  app. One language on the headset; more work.

Things to note from the code:
- The HP stream uses "compound" HEVC subframes and a DON reorder buffer (`CompoundHEVCDONReorderBuffer.swift`).
  iShareScreen shows "per-tile fps". So a frame is made of tiles (unverified how many and how big). Tiles could
  let a software decoder use several cores.
- On Apple silicon VideoToolbox returns `444f` (4:4:4) surfaces (`HEVCDecoder.swift:190`). The code warns that
  hardware without 4:4:4 falls back to a CPU decoder (`HEVCDecoder.swift:272`).
- No sign in the negotiation code that the client can ask for 4:2:0 (grep for chroma/444/420 found nothing in
  `AppleMediaNegotiation.swift`). Unverified either way.

## 5. Frame hardware (from ../f1frame)

From `../f1frame/docs/results/2026-11-01-steamframe-linux-recon.md` (measured over ssh):
- SteamOS 0.4.5, kernel 6.18 aarch64, Snapdragon 8 Gen 3 (SM8650), 15.6 GB RAM. gcc/clang/cmake on the device.
- Vulkan 1.4, Turnip Adreno 750, with `VK_EXT_external_memory_dma_buf`, `VK_EXT_image_drm_format_modifier`,
  `VK_KHR_sampler_ycbcr_conversion` (zero-copy NV12 import is possible).
- OpenXR runtime: SteamVR. gamescope + vrcompositor.
- Hardware decoder `qcom-iris-decoder` (V4L2 stateful m2m): H264, HEVC, VP9 in; **NV12, NV21, Q08C, RGBA out**.
- f1frame STATUS: `v4l2m2m` hung in their reader loop; they use software decode for now.

Public driver work: the upstream iris HEVC decoder was tested on SM8550/SM8250, not SM8650, and fails 10-bit
streams ([LKML](https://lkml.iu.edu/hypermail/linux/kernel/2504.1/04555.html)). No source says 4:4:4 is
supported. Inference: HEVC 4:4:4 hardware decode on the Frame is **not available** (unverified; test with
`v4l2-ctl` and a 4:4:4 clip).

Display: 2160 × 2160 per eye, LCD, about 110° FOV, 72–144 Hz
([Valve wiki](https://developer.valvesoftware.com/wiki/Steam_Frame)).

## 6. Crispness

How f1frame gets sharp panels (`../f1frame/native/xr/main.cpp:4023`, `docs/history/STATUS-log-2026-11-06.md:203`):
- A projection (3D) layer is rendered at eye-buffer size and then resampled → blur.
- An `XrCompositionLayerQuad` is sampled by the compositor **once, at display resolution** → sharp.
- SteamVR allows 16 layers per frame. Curved screens = several flat quad strips (no cylinder extension in SteamVR).
- So: put the decoded desktop in a swapchain image and show it as one quad layer (or a few strips if curved).

Pixel budget (estimate):
- 2160 px over about 110° ≈ 20 pixels per degree (PPD) average; more in the lens center.
- A 3840-px-wide desktop shown 1:1 at 20 PPD needs about 190° of view. At a normal 60–70° screen width, the
  Frame shows about 1200–1400 px across. A 4K stream is then downsampled about 3×.
- So 4K is not "1:1 native" in the headset. It helps only as supersampling, and only if the downsample is filtered
  well (mipmaps in the quad swapchain — check if SteamVR uses them; unverified).
- What makes text crisp here: (1) 4:4:4 chroma (colored text and subpixel edges), (2) good filtering, (3) a
  macOS UI scale that matches the PPD (for example a HiDPI 2× mode of a smaller point size), (4) no extra resample
  in a 3D layer.
- We still give the user the full choice of resolution, as visionOS does. The defaults come from tests.

## 7. Mac side: virtual displays

- With Apple HP, macOS makes the virtual displays itself (one or two; shellhop `docs/vnc.md`, rootshell README).
- With our own Mac app: no public API. `CGVirtualDisplay` is private; BetterDisplay, BetterDummy, VoidDisplay and
  Frame Control use it. Not allowed on the Mac App Store; can break between macOS versions
  ([go-macos/virtualdisplay](https://pkg.go.dev/github.com/go-macos/virtualdisplay),
  [force-hidpi](https://github.com/sammcj/force-hidpi)). The public alternative is a DriverKit extension with an
  entitlement from Apple.

## 8. Options

| | A. Apple HP client on the Frame | B. Own Mac host + own Frame client | C. Use / extend Sideframe |
|---|---|---|---|
| Mac app needed | No (built-in Screen Sharing) | Yes | Yes (theirs) |
| Virtual displays, 1 or 2 | From macOS, free | `CGVirtualDisplay` (private API) | Not today |
| Resolution choice | macOS modes / Match Client | Any | `--scale` only |
| Chroma | 4:4:4 (fixed by Apple) | Our choice: 4:2:0 HW→HW, or 4:4:4 | 4:2:0 (unverified) |
| Frame decode | Software (very probably) | Hardware V4L2, zero copy | Hardware V4L2 |
| Latency control | Apple's (no retransmit, keyframe stalls) | Full | Theirs |
| Protocol risk | Reverse-engineered; Apple can change it | None | None |
| Work | Port rootshell transport + SW decoder + XR app | Mac app + XR app + own protocol | Smallest |

## 9. Next steps (proposed)

Decision 2026-11-15: option A only (ADR 0001). Decoder spike plan: `docs/spikes/decoder-spike.md`.


1. **Try the existing apps** on the Frame: Sideframe, Frame Control "Mac in the headset". Note latency, crispness,
   input. If one is good enough, stop or contribute to it.
2. **Decoder spike on the Frame** (decides A or B):
   - `v4l2-ctl -d /dev/video-dec0 --list-formats-out-ext` and a short HEVC 4:4:4 clip through `hevc_v4l2m2m`.
   - Software decode speed of HEVC 4:4:4 8-bit at 1920×1080, 2560×1440, 3840×2160, 60 fps, with `ffmpeg -threads N`
     (clip from `x265 --output-csp i444` with screen-like content).
   - If software 4K60 4:4:4 is far too slow, A cannot reach the 4K goal; B (or A at lower resolution) wins.
3. **Standard VNC first** (as you asked): a small OpenXR + Vulkan app with one quad layer, fed by Standard RFB
   from macOS Screen Sharing. Protocol reference: rootshell-vnc `RFBProtocol` (MIT). This also gives us the quad
   layer, input and keyboard paths that every option needs.
4. Write ADRs for: language on the headset (C++ vs Swift), option A vs B, and the input path (Bluetooth/USB
   devices on the Frame vs Mac keyboard and mouse).

## 10. Stalls with two Macs: the Macs, not the Frame (measured 2026-12-10)
Session 09:17-10:07 (50 min), two Macs on Ethernet, one 4K virtual display each, Frame on 6 GHz Wi-Fi, a video
meeting with the mic. Source: the run log and `stats-*.jsonl` of that session (copied to `tests/`, not in git).
- Stuck picture (`frozen_ms` >= 300 in a second): Mac 192.168.2.192 27 s, Mac 192.168.2.87 114 s. They are not
  at the same time: 3 seconds with both (within 1 s), and chance alone gives 3.1. A Frame cause (its Wi-Fi, CPU
  or GPU) would stop both Macs together. Packet loss is the same: not at the same time more than chance.
- In most stuck seconds the video still arrives (tiles 40-60 fps, no loss) but nothing is shown: the decoder
  waits for a keyframe after a loss, and the Mac takes 0.5-3.3 s to send it (`recovery_max_ms`, `kf_stall`).
- Mac .87 (the meeting): 30-38 fps while it sends 0.8-1.5 MB/s, jitter p95 366 ms (Mac .192: 57 fps, 74 ms,
  same Wi-Fi path). Bursty, late frames from one Mac only: its encoder or sender does not keep up.
- Frame side, same session: CPU 58 % idle, GPU p95 8-10 ms, decode avg 3-4 ms per picture, no memory pressure.
- Not the cause of the stalls, but it limits smoothness: the XR loop runs 35-55 times a second (not 90), one
  Mac or two, so a tile shows at most about 40 pictures a second. Unverified why.
- The two Macs (user, 2026-12-10) are hosts, not VMs: the Mac mini M4 is 192.168.2.87 (the one that struggled)
  and the MacBook Pro M4 is 192.168.2.192. The Mac mini also runs a macOS VM all the time (where Claude runs),
  and disk space is almost full on both the VM and the Mac mini. Likely reason why .87 struggles (unverified).
- Good news for the performance tests: the Frame keeps up with two 4K streams and a meeting for 50 min.

## Open questions
- Where are video packets lost? Known (ADR 0009, "Where video packets are lost", 2026-11-28): the Mac sends
  them and the Frame's `wlan0` never gets them; not the Frame's driver or UDP buffer. Not proved yet: whether
  the access point got them. Next step (not started): the user has ssh access to the access point; capture
  there at the same time as on the Mac and the Frame (`tcpdump`, headers only), and compare by SSRC and
  sequence number with `tests/loss/compare.py`. That shows if the loss is before the access point (wired side,
  or the Mac's network) or on the air to the Frame.
- Can an HP client ask the Mac for 4:2:0 HEVC? (Read pippin/iShareScreen source — read only, AGPL.)
- Tile size and count in the HP stream; does it help multi-core software decode?
- Does SteamVR use mipmaps of a quad-layer swapchain when it downsamples?
- Input: when a Bluetooth keyboard and mouse pair with the Frame, does our OpenXR app get the events (evdev /
  SteamVR), or does SteamVR take them? Sideframe and Frametop both use a keyboard on the Frame, so it is possible.
- Mac keyboard and mouse as the input device (as visionOS does): the Mac app would need to send them; with
  option A the Mac already gets them locally — but then the cursor must move onto the virtual display.
