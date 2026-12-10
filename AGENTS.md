# AGENTS.md — start here

ScreenPane is a native Steam Frame XR app: Mac screen sharing (Apple High Performance mode) on the Frame, so you can use the Frame as a screen for the Mac. Built on pippin (ADR 0003). Name chosen by the user on 2026-11-23.

## Read first, in this order
1. `docs/plan.md` (milestones).
2. `docs/decisions/0003-build-on-pippin.md` and `0002-module-layout.md`.
3. `docs/spikes/decoder-spike.md` (measured facts about the Frame).


## Hard rules
- Rust is the main language (user, 2026-11-23). Edition 2024, Rust >= 1.95. Workspace layout: ADR 0002.
- Facts need a source. Mark unverified claims "unverified".
- Do not change contract files (listed in docs/contracts.md) without an ADR.
- `vendor/pippin` follows branch `upstream-ready` of the fork `zipleen/pippin` (ADR 0007): upstream's `main` plus our commits for
  upstream. Change pippin only as small commits (one change per commit, upstream's rules:
  `docs/upstream/pull-requests.md`, no ScreenPane code). Use it through `crates/pippin-core`. The user opens the upstream pull requests.
- Licenses: MIT/Apache/BSD ok. MPL: keep header. GPL/AGPL: read only, except pippin (AGPL-3.0-or-later), which we build on (ADR 0003): keep its headers; our code is AGPL-3.0-or-later (`// SPDX-License-Identifier: AGPL-3.0-or-later` on top of each file).
- Write docs in short, simple English (ASD-STE100 style).
- Log with `tracing` (`info!`, `debug!`, ...). Never log secrets.
- Secrets (passwords, keys, tokens) are typed at run time and kept in memory only. Never take them as a command-line argument or environment variable, and never write them to disk, logs or the clipboard. The only exception: saved Mac passwords, encrypted with a PIN-derived key in `~/.config/screenpane/vault` (ADR 0008).
- Build output must not be on the shared folder (`/Volumes/My Shared Files`): it cannot memory-map object files. Set `CARGO_TARGET_DIR` (see `docs/testing.md`).
- Test tools and raw results stay in `tests/` (not in git). Put every finding in `docs/`.

## Where the details are
- Why (ADRs, with a table): `docs/decisions/README.md`. Add an ADR for every non-obvious choice.
- Module layout: `docs/decisions/0002-module-layout.md`.
- Facts about limits and libraries, with sources: `docs/research.md`.
- Build, test and device test plan (Mac and Frame): `docs/testing.md`.
- Keyboard path, layouts, dead keys (accents) and the mouse pointer: `docs/keyboard.md`.

