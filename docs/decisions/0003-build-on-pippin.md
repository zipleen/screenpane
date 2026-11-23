# 0003 Build the Frame client on pippin (AGPL-3.0), in Rust

Status: accepted (2026-11-23, user: "it looks like we should use this pippin as a base, maybe rust for the very
performance pipeline then. maintaining compatibility with pippin would be awesome, so we could create a client for the
frame which would use pippin as a source. I can then open a PR for them"; and "I won't be making this closed source
or sell it").
Changes ADR 0001 in one point: pippin is no longer "read only". The rule "Apple protocol only" stays.

## Context
- pippin (https://github.com/jonesy827/pippin, AGPL-3.0-or-later, Rust) is a working client for Apple High
  Performance Screen Sharing on Linux. Facts from the spike (`docs/spikes/decoder-spike.md`):
  - It builds on the Frame in 1m47s (cargo 1.100, aarch64), connects to a real Mac and shows video at 1080p.
  - Apple's stream: 4 tiles, WPP on, 1 slice per access unit, 4:4:4. Software decode took 1.2 ms per access unit.
  - Stage 1 (synthetic 4K, fast cores, WPP or 4 bands): p95 9-12.5 ms at 60 fps for 10 minutes. No hardware 4:4:4.
- What pippin is not: an XR app. It is a flat window. Mouse clicks and keys did not work in the Frame desktop
  session (touch events are not handled - unverified cause). It cannot reach 4K pixels in a window on the Frame.
- The project goal is a client that is easy to install on the Frame and feels like visionOS Mac Virtual Display.
- The owner will keep the project open source and will not sell it, so AGPL is acceptable.

## Decision
- Base the Frame client on pippin's protocol, session, RTP and decode code (Rust). Use pippin unchanged (pinned
  submodule, ADR 0002), stay wire-compatible, and send general fixes upstream as pull requests (the owner opens them).
- Put the performance pipeline (RTP/SRTP, access units, decode threads on the fast cores, upload to the GPU) in Rust.
- The app is Frame-native: an OpenXR app on SteamVR, not a Linux desktop window (user, 2026-11-23). The XR front end
  (head pose, layers, controller input) is new code, in this repository. pippin's desktop UI is not used.
- Our code is licensed AGPL-3.0-or-later, the same as pippin, with their copyright and license headers kept.
- Do not copy code from other AGPL/GPL projects (iShareScreen, open-screen-sharing): those stay read only.
- rootshell-vnc (MIT) stays a protocol reference. The Swift port to Linux in `docs/research.md` section 4 is no longer
  the plan.

## Consequences
- `AGENTS.md` license rule: AGPL is allowed for pippin-derived code only (edited with this ADR).
- The module layout ADR (0002, referenced from AGENTS.md) must be written for a Rust workspace. The "wrap Apple-only
  Swift files in `#if canImport`" rule only matters for any Swift left in the repo.
- Upstream is young (few commits, one merged PR on 2026-11-22). It may change fast or not take our changes. Keep our
  patches small and separate so a rebase stays cheap. Ask the pippin owner before a large change (for example
  splitting it into a library crate).
- A macOS update can break the protocol; we inherit pippin's fixes.
- Risks that stay open: Wi-Fi loss (the Mac does not retransmit; frozen time 0.3 s to 11.3 s in three runs), 4K on the Frame
  (needs an XR texture, not a window), input on the Frame, and how to install it without a read-only root problem.
