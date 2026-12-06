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

Step 2: two Macs in `xr`. Design (lead, 2026-12-05):
- **One canvas for all Macs.** The canvas is the columns of Mac 1's displays, then Mac 2's, left to right, top
  aligned (`screenpane-render` `Column`, `CanvasLayout`). One panel per column. The converter, the quad layer and
  `Arrangement::surface_regions` do not change.
- **One feed per Mac** (`Feed`: a source, its own `TileStore`, its own pending tiles). Tile numbers stay local to
  the feed; the feed's `tile_base` (the sum of the tiles of the feeds before it) is added only at
  `Converter::put_tile`. The feeds are a `Vec`; no feed = the Connect page (old `Source::Waiting`).
- **`macs.rs`** (pure, unit tested): `combine` makes the canvas columns and one `MacSpan` per feed (x, width,
  height, tile_base, tiles); `Router` maps a canvas point to (feed, x and y on that Mac). A drag stays on the Mac
  where the button went down. Keys go to the Mac of the last pointer event (focus). Cursor shapes: the cache ids
  of two Macs can be the same, so the id in the XR cursor cache has the feed number in its top 4 bits.
- **Start:** `xr --second-host HOST [--second-user USER]` (password on the terminal, like `stats`), and
  `--clip-dir2 DIR` (a second clip source, for tests without Macs). Both feeds then use shared ports.
- **Per Mac:** reconnect, curtain, cursor shapes, stats lines. The menu shows both Macs; Disconnect ends both.
- Later: connect a second saved Mac from the menu; clipboard between the Macs.
- Steps (each builds, and the core tests pass): 1 `macs.rs`; 2 feeds in `xr.rs` (one Mac works as before);
  3 input routing and cursors; 4 `--second-host` and `--clip-dir2`; 5 menu and stats; 6 a core test with two
  clip sources.

Step 4 status (2026-12-05): built (`xr --second-host`, `--second-user`, `--clip-dir2`), to test.

Step 6 status (2026-12-05): built (`xr_app_shows_two_feeds_side_by_side` in `core_xr.rs`), passed on the Frame (core suite, 2026-12-05).

### Stats panel
Each Mac has its own `--stats-json` file: Mac 1 the plain name, a later Mac `-2`, `-3` (the first free slot; display 2
adds `-display2`). Each feed reads its own files and keeps its own history, so they leave with the feed. With two
Macs, the session charts (bandwidth, fps, decode, loss, resends, frozen time, audio) have one line per Mac ("Mac 1",
"Mac 2"); the Frame charts (CPU, Wi-Fi, drops) stay single. The summary has one line per Mac.

### Clipboard
One hub for the whole app (`pippin-core` `clipboard.rs`). Each session is a member; the hub keeps the shared value.
- The first message of a Mac (the prime): if other Macs are there and the hub has a value, the Mac gets the hub
  value. Else the prime becomes the hub value. Nothing is sent to the others.
- A later message with the hub fingerprint is ignored (echo or no change). Else it becomes the hub value and goes
  to all other Macs, except those that already have it.
- Text: CRLF becomes LF. Images: PNG as is, TIFF becomes PNG. Images are compared by pixels. Too large: not sent.
- One Mac alone: nothing is sent. A Mac that ends leaves the hub. Logs show only kind and size.

## Consequences
- Twice the decode work when both Macs change at the same time. Losses (the Mac does not resend video) happen on
  both streams.
- Two sessions with sound on play two audio streams.

## First live test with two Macs (2026-12-06, 00:37-00:45)
Source: `~/.local/state/screenpane/run-20261206-003719.log` and `stats-15553.jsonl`, `stats-15553-2.jsonl` on the
Frame. Mac 1: Mac mini (192.168.2.87), shared screen. Mac 2 (192.168.2.190) added from the menu (the first try had
a wrong password; the session went on with Mac 1). Frame on 6 GHz Wi-Fi, receive 576 Mbit/s.
- 00:41:05, 0.3 s after Mac 2 connected, **Mac 1 changed its own mode from 2384x1456 to 5120x2880** (the app did
  not ask: no "asking for ... display(s)" line; resolution fixed). Why: unknown (unverified).
- 00:41:05-00:42:05 (the "heavy breakage"): canvas 8960x2880 (5120 + 3840; the runtime's maximum swapchain is
  8192). Mac 1 decode 9-10 ms per tile, decoder busy 100%, 26-29 pictures/s shown; the XR loop fell to 24-37
  frames/s (draw CPU 30-40 ms, GPU 21-24 ms per frame; normal: 1 and 3 ms). Mac 1 showed 50-65% "loss" and about
  12,000 "Could not find ref" decoder errors in that minute.
- **Not the network:** in the same seconds Mac 2 had 0% loss on the same Wi-Fi, and both Macs together sent about
  45 Mb/s. Mac 1's losses came from the Frame being too busy to read its packets.
- 00:42:05 the user set Mac 1 back to 2384x1456 (from an iPad). After that, to the end: both Macs 0% loss, XR
  90 frames/s, GPU 3.4 ms, decode 1 ms (Mac 1) and 2.7 ms (Mac 2) per tile. Two Macs work at these sizes.
- To do: keep the canvas at most 8192 wide (one quad per Mac, or ask a smaller mode); warn when a Mac goes
  above 4K; find out why Mac 1 changed its mode.
- Same run, 00:49-00:51: Mac 1 went to 5120x2880 three more times (the user changed modes). It broke each time,
  also after Mac 2 was disconnected (00:50:38): one Mac at 5120x2880 is already too much for the Frame (decoder
  errors, GPU 13 ms). At 3840x2160 and below it was smooth. So the limit is the Mac's mode, not the second Mac.
- Cap: each display is kept at 3840x2160 or less (`macs::ModeCap`, run in `Live::check_cap` on every canvas size). One
  display above 4K: ask once for 3840x2160 (same shape). If the Mac still shows more, or with two displays per Mac
  (Apple's viewer never resizes them), the Mac tab shows a red warning and the log warns once per mode. A size within
  4K resets it. A canvas wider than the runtime's maximum swapchain is logged. To test live: does a shared screen
  accept the resize?
