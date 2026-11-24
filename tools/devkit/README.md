# SteamOS Devkit Client on macOS

Valve's SteamOS Devkit Client (MIT) copies a build to a paired SteamOS device (the Frame) and adds it to the library
as "Devkit Game: <name>". Valve ships it for Windows and Linux only. `macos.patch` makes the current upstream
(v0.20261029.0) work on macOS; `setup-macos.sh` clones, patches, installs and starts it.

What the patch changes (findings: `docs/m3-research.md`, "SteamOS Devkit Client"):
1. SSH key permissions: `chmod` on macOS as on Linux. Upstream runs the Windows `icacls.exe` branch on macOS and
   fails; this was the only fix in github.com/3Samourai/SteamOS-Devkit-Client-MacOS (it removed the check).
2. Remote shell: opens Terminal.app with AppleScript and waits until it ends (from github.com/oatmealdome's fork,
   with shell quoting instead of its fixed `~` -> `/home/deck`; the Frame's user is `steamos`).
3. File browser: FileZilla from /Applications with `open -a`.

Not tested on a Mac yet.
