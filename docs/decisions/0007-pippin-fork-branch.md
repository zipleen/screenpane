# 0007 pippin changes: a branch on the user's fork

Status: accepted 2026-11-23 (user chose "Fork, point submodule" over "Upstream PR first, wait").
Changes the "never edit vendor/pippin" rule of ADR 0002 and AGENTS.md.

## Context
- We need changes in pippin that upstream does not have yet: curtain mode (`Session` cannot send the message:
  its control channel is private), the dump index (replay tests), and later a configurable `MAX_BACKING`
  (ADR 0006).
- Waiting for each upstream pull request to merge would block these features.

## Decision
- `vendor/pippin` follows branch `screenpane` of `https://github.com/zipleen/pippin` (`.gitmodules`), based on
  the upstream commit we pinned (5f3cc89). Remote `upstream` in the submodule is jonesy827/pippin.
- Each change is one small commit in pippin's own style, with no ScreenPane code, so it can go upstream as a pull
  request as it is. The user opens the pull requests.
- When upstream merges a change, rebase `screenpane` on upstream and drop our copy.
- Patch files in `docs/upstream/` are no longer needed for changes that are on the branch.

## Consequences
- The user must create the fork on GitHub and push branch `screenpane` (the agent has no GitHub login). Until
  then, a fresh clone cannot fetch the pinned submodule commit.
- Our pippin commits keep pippin's license (AGPL-3.0-or-later) and headers.
- Commits on the branch (2026-11-23): `bcaeb73` dump index, `284b3a8` curtain mode.
