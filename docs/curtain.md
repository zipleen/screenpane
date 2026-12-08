# Curtain, real screen and virtual screen

Status: the curtain is removed from ScreenPane and is not in our pippin commits (user, 2026-12-08, ADR 0014). This file
keeps what we know, in case we want it back.

## The short version
"Curtain" was the wrong name. The real question is whether the viewer asks for a virtual display (the Mac's log and the
user's tests in bismon, 2026-12-08, macOS 27; `shellhop` ADR 0065):
- **Virtual display asked for** (always, in Apple's viewer in High Performance mode): the Mac makes a new display for the
  viewer and turns its own monitors off. One or two virtual displays work.
- **No display request:** the Mac sends its real main screen, also in High Performance. Its monitors stay on. Only the
  main screen can be shown: the Mac chooses the screen of the video itself, and SetDisplay moves only the pointer.

ScreenPane and pippin always sent a display request, so they never asked for the real screen.

## What ScreenPane did until 2026-12-08
Two different things had the name "curtain":
1. **The menu option Curtain / Show** (`--curtain`, `--curtain-note`). It sent Apple's session visibility message (type
   12; layout from rootshell-vnc, MIT). No log shows an effect. On 2026-11-28 the menu sent "Show" and the Mac's state
   did not change. (User report, 2026-11-27: a change seemed to work at the next connect. Unverified; ADR 0009.)
2. **The display attribute** (`--virtual-display-attributes`, offset 0x7E of the display record). ScreenPane sent 0 (as
   rootshell-vnc). Apple's viewer and upstream pippin send 4. We changed it to 0 in November, because the Mac's own
   display stayed black.

## What the logs show (Frame, `run-*.log`)

| Asked for | The Mac's session flags | Picture |
|---|---|---|
| 1 display, attribute 0 | "curtain off", cannot be changed | HEVC over UDP, 4 tiles, up to 58-59 pictures/s |
| 2 displays, attribute 0 | "curtain on", can be changed | Two streams of 3840x2160 |
| 1 display, attribute 4 | not recorded (the flags were not logged then) | The Mac's own display was black |

Two answers with attribute 0 were strange (`run-20261206-003719.log`):
- 192.168.2.87: asked for 3840x2160, got 2384x1456 (1192x728 points). That size is not in our request.
- 192.168.2.190: 3840x2160, and 0.3 s later 5120x2880 (2560x1440 points). That is above the maximum in our request.

Not explained. Attribute 0 alone does not give the real screen: bismon sends 0 too, and the Mac's log then says
`virtualDisplayCount 1`. The second answer can be a virtual display that goes back to a mode it remembers. Also not
explained: the Mac told us "curtain off" with one display and attribute 0.

The flags are in the Mac's DisplayInfo2 message (0x02: the curtain can be changed, 0x04: the session is on the Mac's
own display; as rootshell-vnc reads them).

## Now
- ScreenPane always asks for virtual displays, with attribute 4, as Apple's viewer and upstream pippin do.
- The Mac's own display goes dark during a session, also with one screen.
- Nobody has checked yet that the strange sizes above are gone.

## What we lose: the Mac's own keyboard and mouse
The user's first wish was to wear the headset and work with the Mac's own keyboard and mouse.
- With a virtual screen in a shared session the Mac showed a lock screen, so its keyboard and mouse could not be used
  (first live test, 2026-11-23, `docs/m3-research.md`).
- With attribute 0 and one display, nobody wrote down a test of the Mac's own keyboard and mouse. The Mac reported that
  the session was on its own display, so it could have worked (unverified).
- What works now: pair a Bluetooth or USB keyboard and mouse with the Frame (ADR 0005).

This wish is the best reason to bring the real screen back.

## If we want the real screen back
1. Prove it first: connect with one display, and list the displays on the Mac (`CGGetOnlineDisplayList`) before and
   during the session, with attribute 0, with 4, and with no display request at all. Each time, try the Mac's own keyboard
   and mouse.
2. Make it one clear choice, "Virtual screen / Mac's real screen", not a curtain. Say that the real screen is visible
   at the Mac, and that only one screen works.
3. Only then think about pippin. Upstream is High Performance with a virtual display only.

Old code: pippin branch `screenpane` (`284b3a8` message 12; `7774240` attributes and flags), and ScreenPane at `3327bdf`.
