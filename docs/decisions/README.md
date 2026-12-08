# Decisions (ADRs)

Add an ADR for every non-obvious choice. One file per decision: `NNNN-short-name.md`.
Each ADR has Status (with date and the user's words if the user decided), Context, Decision, Consequences.

| # | Title | Status |
|---|---|---|
| [0001](0001-apple-screen-sharing-only.md) | Use only Apple's Screen Sharing protocol | accepted 2026-11-15 |
| [0002](0002-module-layout.md) | Module layout: Rust workspace that uses pippin unchanged | proposed 2026-11-23 |
| [0003](0003-build-on-pippin.md) | Build the Frame client on pippin (AGPL-3.0), in Rust | accepted 2026-11-23 |
| [0004](0004-ui-egui.md) | Menus with egui, rendered into a quad layer | built 2026-11-24, to accept |
| [0005](0005-keyboard-mouse-evdev.md) | Keyboard and mouse: read evdev devices on the Frame | accepted 2026-11-23 |
| [0006](0006-two-screens.md) | Two screens: one wide canvas shown as two panels | replaced by 0009 |
| [0007](0007-pippin-fork-branch.md) | pippin changes: a branch on the user's fork | accepted 2026-11-23 |
| [0008](0008-saved-passwords.md) | Saved passwords: encrypted with a key made from a PIN | accepted 2026-11-24 |
| [0009](0009-two-displays-two-streams.md) | Two screens: two Mac displays, two video streams | built 2026-11-27 |
| [0010](0010-remote-mic-helper.md) | The Frame's microphone on the Mac: our own small helper | built 2026-11-27, to accept |
| [0011](0011-two-macs.md) | Two Macs at the same time: shared media ports, one connected socket per Mac | accepted 2026-12-05 |
| [0012](0012-steamvr-overlay.md) | ScreenPane as a SteamVR overlay (OpenVR); OpenXR removed 2026-12-08 | accepted 2026-12-07, built |
| [0013](0013-package-own-ffmpeg.md) | A package to download, with our own FFmpeg in the app | accepted 2026-12-08 |
| [0014](0014-virtual-displays-only.md) | Virtual displays only, no curtain | accepted 2026-12-08 |
