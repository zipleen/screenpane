# Pull requests for upstream pippin (2026-12-08)

Our pippin commits were made again on upstream `main` (`4902bcf`), by upstream's rules. The user opens the pull
requests. Nothing is pushed yet.

## Branches in `vendor/pippin`

| Order | Branch | What |
|---|---|---|
| 1 | `pr/keyframe-retry` | Ask again for a keyframe when the host doesn't answer |
| 2 | `pr/reoffer-points` | Re-offer media when only the display's points change |
| 3 | `pr/keyframe-after-clear` | Ask for a keyframe when the viewer clears its picture |
| 4 | `pr/audio-stats` | Count the Mac's sound in the stats line |
| 5 | `pr/dump-index` | Write an index next to the `PIPPIN_DUMP_HEVC` dump |
| 6 | `pr/tile-log` | Log what happens to each tile at debug level |
| 7 | `pr/share-ports` | Add `--share-ports` for sessions to two Macs at once |
| 8 | `upstream-ready` | Add `--displays 2` for a second Mac display in its own window |

- 1 to 7 are one commit each, directly on upstream `main`. They do not need each other.
- 8 needs 1 to 7. `upstream-ready` has all 8 commits. Open 8 last; rebase it when the others are merged.
- ScreenPane uses `upstream-ready` too. Curtain mode does not go upstream and is removed: `docs/curtain.md`.

## Upstream's rules (its CONTRIBUTING.md and AGENTS.md)
- Commit subject: short, imperative, sentence case, no prefix. The body says why.
- `cargo test` passes and `cargo clippy --all-targets` gives no new warnings.
- A wire format change has a vector in `src/interop_tests.rs`. A README change is in the same commit.
- The pull request says which AI tool and model made it and what it did, what was run against a real Mac (macOS
  version), and what was not.
- No code or disassembly from Apple's software. Ours has none. The disassembly in `docs/m3-research.md` was for the
  microphone only; no pippin commit uses it.

## Text for each pull request
Title: the commit subject. Body: the commit body, then the "Tested" text below, then this end:

> **AI assistance:** written by Claude Code with Claude Opus 5.5: the code, the tests and this text. I ran the live
> tests.
>
> `cargo test` and `cargo clippy --all-targets` pass with no new warnings (Debian trixie, arm64, Rust 1.100.0).
>
> 🤖 Generated with [Claude Code](https://claude.com/claude-code)

"The first version" below is the same change on our old branch, used through ScreenPane (a headset client that
compiles pippin's session code), not through pippin's own viewer.

| PR | Tested |
|---|---|
| 1 | The first version ran against macOS 27 over Wi-Fi: in about 5 minutes with 92 losses it asked again 20 times, and there was no 3 s freeze (before: about one per minute). This exact commit was not run against a Mac. |
| 2 | Found on macOS 27: the video stopped after a change from 1920x1080 at 2x to 3840x2160 at 1x. This exact commit was not run against a Mac. |
| 3 | Found in ScreenPane, which clears its picture in the same way. The change in pippin's viewer was not run against a Mac. |
| 4 | The first version ran against macOS 27: about 101 audio packets per second. This exact commit was not run against a Mac. |
| 5 | Not run against a Mac. |
| 6 | The first version ran against macOS 27. This exact commit was not run against a Mac. |
| 7 | The first version ran for 60 s against two Macs at the same time, over Wi-Fi: video and sound from both, and each socket got only its own Mac's packets. This exact commit was not run against a Mac. |
| 8 | The first version of the protocol part ran against macOS 27 in several sessions (two 3840x2160 displays, two streams), with display attribute 0. This commit sends 4, as Apple's viewer does; that was not run against a Mac. The second window was not run against a Mac. The message format comes from the macOS unified logs while Apple's viewer connected, and the RTCP port from rootshell-vnc (MIT). |

Before you open 8: start pippin from `upstream-ready` with `--displays 2` against a Mac, and change the text.

## Maybe later (not made yet)
- Make `DisplayRequest::MAX_BACKING` configurable, and maybe the media ports (ADR 0006).
- `src/ui/render.rs` subtracts 0.5 from Cb/Cr. Neutral 8-bit chroma is 128/255, so grey gets about 1 level of
  magenta (found by `cpu::tests`, 2026-11-23; our shader uses 128/255).
- Guard `set_tcp_user_timeout` with `cfg(target_os = "linux")` (`docs/testing.md`).
