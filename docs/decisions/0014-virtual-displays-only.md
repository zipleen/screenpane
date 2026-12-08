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

## Update 2026-12-08: choose the resolution
User: "we might want to not have dynamic resolution but instead select which resolution we want."
- "Follows size" (`--resolution dynamic`), `--pixels` and `--scale` are gone from `xr`. The choice is 1280x720, 1440x900,
  1920x1080 (default) or 2560x1440 points, the same list as bismon (`shellhop` ADR 0065).
- Two pixels per point while that fits 3840x2160. 2560x1440 gets one: 5120x2880 is more than the Frame can decode.
- One screen only. The Mac does not resize two virtual displays: change them in its Displays settings.
- A fixed 2560x1440 works in bismon (user). Not tried in ScreenPane with a Mac yet.

## Consequences
- The Mac's own display goes dark during a session, also with one screen.
- The Mac's real screen cannot be shown.
