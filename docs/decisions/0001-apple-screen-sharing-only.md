# 0001 Use only Apple's Screen Sharing protocol

Status: accepted (2026-11-15, user: "I want only to use apple's protocol. no point in creating a new app, when the mac
has this possibility natively.")

## Context
- Options were compared in `docs/research.md` section 8: (A) an Apple Screen Sharing client on the Frame,
  (B) our own Mac host app and protocol, (C) extend Sideframe.
- macOS already has a Screen Sharing server with High Performance (HP) mode, one or two virtual displays,
  resolution choice, audio and a login flow. HP needs an Apple-silicon Mac with macOS 14 or later and a direct UDP
  path (shellhop `docs/vnc.md`; pippin README).

## Decision
- The Frame app is a client of the built-in macOS Screen Sharing server. Nothing is installed on the Mac.
- Standard mode (RFB over TCP) first, then High Performance (HEVC over UDP/SRTP).
- No own Mac host app, no `CGVirtualDisplay`, no Sunshine.
- Protocol reference: rootshell-vnc (MIT). pippin, iShareScreen and open-screen-sharing are AGPL/GPL: read only.

## Consequences
- The HP video format is fixed by Apple: HEVC 4:4:4 (pippin, iShareScreen, rootshell-vnc `HEVCDecoder.swift:190`).
  The Frame hardware decoder very probably cannot decode 4:4:4 (unverified). The decoder spike
  (`docs/spikes/decoder-spike.md`) must show that the Frame can decode it fast enough, or which resolution is the limit.
- The protocol is reverse-engineered. A macOS update can break it. We must watch rootshell-vnc and pippin changes.
- Latency and loss behavior are Apple's: no retransmit of lost video; recovery waits for an IDR (pippin README).
- Two virtual screens come from macOS for free once one screen works.
