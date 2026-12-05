# 0011 Two Macs at the same time

Status: accepted 2026-12-05. Step 1 (connection test) passed with shared ports. Step 2 (app) to do.
User, 2026-12-05: connect a second Mac, so that the Macs are side by side (one screen each, maybe two) and the
pointer moves between them "seamlessly".

## Context
- pippin binds its local UDP media ports to the Mac's ports: 5900 (control and audio), 5901 (video), 5902
  (display 2) (`vendor/pippin/src/session/mod.rs`, `run`). pippin's README said: one session per client machine.
  A second session, also to another Mac, fails at bind time.
- No client port is in the handshake or the media offer (`grep` of `vendor/pippin/src/proto`, 2026-12-05).
- Each Mac sees one ordinary client, so the question in ADR 0006 (can one Mac give two HP sessions) does not apply.
- Load (`docs/spikes/decoder-spike.md`, ADR 0009): one 4K display is about 7 Mb/s mean, 18 Mb/s max, and about
  200% of one core on the Frame at the rates the Mac sends. Two Macs with one display each are about the same
  load as one Mac with two displays, but each Mac can send 60 fps (two displays on one Mac: 30 fps).

## Decision
Step 1: test the connection before the app work.
- App: `screenpane stats --second-host HOST [--second-user USER]` connects to two Macs at the same time, headless.
  Pass: both sessions log pictures per tile for 60 s.
- First try (other local ports, 5910-5912, for Mac 2): **failed** (2026-12-05, `two.jsonl`, `two-2.jsonl` on the
  Frame). Mac 2 logged in and set up its display (canvas in its stats), but 0 video and 0 audio packets reached
  its sockets. Mac 1's audio rate was 202 packets/s while Mac 2 ran and 101 just after Mac 2 stopped. So
  **the Mac sends media to the fixed ports 5900-5902**, not to the port our packets come from.
- Second try: both sessions bind 5900-5902 with `SO_REUSEPORT`, and each socket is connected to its own Mac's
  address with port 0. Linux then gives each socket only its own Mac's packets, from any source port. Checked on
  the Frame (kernel 6.18, 2026-12-05) with two loopback senders: 20 of 20 packets to the right socket each, none
  to the other; `sendto` from a connected socket works. pippin (branch `screenpane`, one upstreamable commit):
  `Config::share_ports` and `--share-ports`. Off keeps the old behaviour. Two Macs must have two IP addresses.
  **Live test: pass** (2026-12-05, 60 s, `two_2.jsonl` and `two_2-2.jsonl` on the Frame, both Macs over Wi-Fi):

  | Mac | Canvas | Video | Pictures/s shown (median) | Decode avg / worst | Mb/s mean / max | Frozen |
  |---|---|---|---|---|---|---|
  | 1 | 2384x1456, 4 tiles | every second | 38.6 | 1.1 / 6.1 ms | 1.6 / 11.5 | 380 ms |
  | 2 | 3840x2160, 4 tiles | every second | 39.3 | 3.0 / 14.5 ms | 9.3 / 25.7 | 520 ms |

  Audio 101 packets/s each (no doubling: each socket gets only its own Mac's packets). Tile loss under 1% in
  every second but the last (40-45%, when both sessions stopped). 8 keyframes after loss per Mac.

Step 2 (after a pass): several sessions in `xr` (one source per Mac), panels per (Mac, display), input to the Mac
whose panel the pointer is on, menu and stats per Mac. To plan after step 1.

## Consequences
- Twice the decode work when both Macs change at the same time. Losses (the Mac does not resend video) happen on
  both streams.
- Two sessions with sound on play two audio streams.
