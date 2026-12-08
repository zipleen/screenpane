# Can our pippin commits go upstream? (checked 2026-12-08)

Answer: the code is fine, but the branch `screenpane` cannot go as it is. Some commits are ready after a new commit
message. The large ones must be made again, with a part that pippin's own app uses.

Upstream is at `4902bcf` (only docs and a website since our base, 5f3cc89). Our 16 commits merge with no conflict. In
the build container (Debian trixie, FFmpeg 7.1, Rust 1.100.0):

| Branch | Tests | Clippy |
|---|---|---|
| upstream `main` | 120 passed | 2 warnings (known) |
| `main` + the 5 commits of PR 1 to 4 | 120 passed | the same 2 |
| `main` + all of ours | 125 passed | 4 new warnings: code that pippin's app never calls |

## What upstream asks for (its CONTRIBUTING.md and AGENTS.md, new since our base)
- Commit subject: short, imperative, sentence case, no prefix. All of ours have a prefix ("media: ...").
- No new clippy warnings. Each wire format change has a vector in `src/interop_tests.rs`. Ours has none there.
- The pull request says which AI tool and model made it and what it did, and what was tested on a real Mac (and which
  macOS version).
- No code or disassembly from Apple's software. Ours has none, but the two-display format comes from the host's logs
  and from rootshell-vnc (MIT): say so in the pull request.

## Plan: small pull requests, in this order

| PR | Commits | State |
|---|---|---|
| 1. Ask again for a keyframe after a loss | bbe25e8, 92467fc | Applies alone. New message only |
| 2. Re-offer media when only the display's points change | 7e2befe | Applies alone. New message only |
| 3. Sound in the stats line | 90b9707 | Applies alone. New message only |
| 4. Index next to the HEVC dump | bcaeb73 | Applies alone. New message only |
| 5. Two hosts at the same time (`--share-ports`) | f482e17 | Make again without the second display's port |
| 6. Curtain mode | 284b3a8, the flags part of 7774240 | Needs a toolbar button or an option, and a vector |
| 7. Two displays | 7774240, bd4d54f, 84621dd, 8b64bf8, c06cf23, fb66497 | One clean series (bd4d54f repairs 7774240), vectors, and a viewer for the second display. Ask the owner first |

Do not send: `set_max_backing` (8891dfc) and `set_display_attributes` (process-wide switches for our tests), the log of
undecryptable packets (35a1d6d, a probe). `request_keyframe` (a5d62bd) is only useful if pippin becomes a library: ask
the owner about that first, because it also decides how 6 and 7 look.
