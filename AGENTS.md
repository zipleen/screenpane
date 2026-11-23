# AGENTS.md — start here

ScreenPane is a native Steam Frame XR app: Mac screen sharing (Apple High Performance mode) on the Frame, so you can use the Frame as a screen for the Mac. Built on pippin (ADR 0003). Name chosen by the user on 2026-11-23.

## Read first, in this order
1. `docs/plan.md` (milestones).
2. `docs/decisions/0003-build-on-pippin.md` and `0002-module-layout.md`.
3. `docs/spikes/decoder-spike.md` (measured facts about the Frame).


## Hard rules
- Facts need a source. Mark unverified claims "unverified".
- Never load a whole file in memory in backend or extension code (20 MB extension limit).
- Do not change contract files (listed in docs/contracts.md) without an ADR.
- Wrap Apple-only files in `#if canImport(...)` so `swift build` works on Linux.
- Licenses: MIT/Apache/BSD ok. MPL: keep header. GPL/AGPL: read only, except pippin (AGPL-3.0-or-later), which we build on (ADR 0003): keep its headers; our code is AGPL-3.0-or-later.
- Write docs in short, simple English (ASD-STE100 style).
- Log with `debugLog(.category, "...")`. Never log secrets.
- Secrets (passwords, keys, tokens) live only in the Keychain through `SecretStore`, die with their owner, and never go to disk, logs, the pasteboard or a command line. Full rules and checklist: `docs/security.md`.
- SwiftUI: use `.sheet(item:)`, not `.sheet(isPresented:)`, when the sheet needs data.
- SwiftUI: show sheets and full-screen covers with `.appSheet(...)` / `.appFullScreenCover(...)` (App/Support/AppEnvironment.swift), never plain `.sheet`. On Mac Catalyst a plain sheet loses the environment and crashes on the first `@Environment(AppModel.self)`.

## Where the details are
- Why (ADRs, with a table): `docs/decisions/README.md`. Add an ADR for every non-obvious choice.
- Module layout: `docs/decisions/0002-module-layout.md`.
- Facts about limits and libraries, with sources: `docs/research.md`.
- Build, test and device test plan (Linux and Mac): `docs/testing.md`. Cloud sessions: `.claude/hooks/session-start.sh` installs Swift + a test sshd.

