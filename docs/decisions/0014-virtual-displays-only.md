# 0014 Virtual displays only, no curtain

Status: accepted 2026-12-08. User: "always only use virtual displays. get rid of the curtain mode completely so it does
not complicate our life."

## Context
- The menu had Curtain / Show, and we asked for displays with attribute 0 (Apple: 4). Together they were confusing: the
  option did nothing that we could see, and with one screen the Mac possibly sent its real screen.
- All facts and open questions: `docs/curtain.md`.

## Decision
- ScreenPane always asks for one or two virtual displays, as Apple's viewer does (attribute 4).
- Removed: `--curtain`, `--curtain-note`, `--virtual-display-attributes`, the menu options and the Mac's state line. Old
  saved values are ignored.
- pippin needs no ScreenPane-only commits: `vendor/pippin` follows the clean branch `upstream-ready` (ADR 0007).

## Consequences
- The Mac's own display goes dark during a session, also with one screen.
- The Mac's real screen cannot be shown.
