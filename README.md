# ScreenPane

ScreenPane shows your Mac's screen in the Steam Frame headset. It uses the Mac's own Screen Sharing
(High Performance mode), so you do not install anything on the Mac. It is built on
[pippin](https://github.com/zipleen/pippin) (ADR 0003).

For developers: start with `AGENTS.md`. Build and test: `docs/testing.md`. Why things are as they are:
`docs/decisions/`.

## Install and start
1. On the Mac: turn on Screen Sharing (System Settings > General > Sharing).
2. On a computer that can reach the Frame: `tools/install-frame.sh`. It builds ScreenPane on the Frame and adds it
   to the Steam library.
3. In the headset: start "ScreenPane" from the library. Type the Mac's address, your account and your password on
   the Connect page.

## Two ways to connect

### Wi-Fi
This works everywhere, but Wi-Fi loses packets in bursts. The Mac does not send lost video again (pippin's
README; we checked it with packet captures, ADR 0009). So after a loss, part of the screen freezes or smears
until the Mac sends a full new picture (a keyframe). Usually this takes about 30 ms, sometimes up to 1.5 s.

### USB cable (best)
Connect the Frame's USB-C port to the Mac with a cable. The Frame then acts as a network card for the Mac, and
no packets are lost. In our test: 60 pictures per second, no lost packets, 90 frames per second in the headset.

- This needs devkit mode on the Frame. SteamOS then gives the Frame 10.86.200.233 and the Mac 10.86.200.234
  (by DHCP; you do not set anything on the Mac).
- On the Connect page, ScreenPane shows "Use the Mac on the cable (10.86.200.234)" while the cable link is up.
- The Mac on the cable must be a real Mac. A macOS virtual machine does not see the host's USB.
- **SteamOS bug:** the ADB service on the same USB port crashes when the computer does not speak ADB, and it
  takes the USB network down with it. After a few crashes, the USB network stays off.
  - For this session only (until the next reboot):
    `ssh -t steamos@frame.local "sudo systemctl mask --runtime adbd.service adbd-pre.service && sudo systemctl reset-failed && sudo systemctl restart usb-gadget-init usb-ncm-gadget@usb0 usb-gadget"`
  - For good: `tools/frame-usb-network.sh` turns ADB off and keeps it off after reboots;
    `tools/frame-usb-network.sh undo` turns it on again. This changes the Frame's system settings, so run it
    only if you do not need ADB.

## Menu
Press the menu button on the left controller to open or close the menu.

A white dot on the menu shows where your controller points. It gets bigger while you hold the trigger.

**Before a session**
- Your Macs: one card for each saved Mac (profile). Choose a card to log in. "Edit" changes it. "+ New Mac" adds
  one. If the Frame has a USB cable link to a Mac, a card for it offers a new profile with that address.
  "App settings" has View, Input and Debug (see below).
- Login: type the password. "Show" puts the password on the menu panel so you can check it. It stays in memory
  only: it is never saved or logged. Choose "Save it: With a PIN" to keep the password, encrypted with the PIN.
  When the PIN field has focus, a big number pad shows. "abc" switches to letters. For a Mac with a saved
  password, type the PIN only.
- Edit Mac: the tab Mac has Name, Address and Account, with an on-screen keyboard. The tab Options is kept with
  the profile: session, curtain, screens, side angle, resolution, sound and microphone. Each option has a help
  line. Save keeps the profile. Delete removes it, and its saved password.

**During a session** (tabs)
- Screens: One or Two. Two asks the Mac for two virtual displays. Resolution: "Follows size" changes the Mac's
  display size when you make the screen bigger or smaller. "Fixed" keeps it. Size, Distance, Height. Recentre
  puts the screens in front of you. Side angle (two screens): "Around me" puts both screens on a curve around
  you. "Flatter" and "Turn in" keep the first screen in front of you, and turn the second one toward you by 10
  degrees for each press (0 is flat, 90 is a right angle). You can also grab a screen with the grip button and
  move it. The profile keeps Screens, Resolution and Side angle.
- Mac: Mac's own display. Curtain hides the picture on the Mac's own display. It works when you connect;
  changing it during a session may do nothing until you reconnect.
- Mic: switch the microphone, pair with the Remote Mic app on the Mac, unlock or forget the pairing.
- App: View (background, pointer size, stats panel), Input (scrolling, keyboard layout) and Debug.
- The bar at the bottom is always there: Disconnect (back to your Macs), Show/Hide stats (charts about the
  stream, see below), Close menu and Quit ScreenPane.

**Debug**
- Log: Detailed writes what each tile did every second, and the Wi-Fi link, to `~/.local/state/screenpane/`.
- Picture copy: "Whole canvas" uses more GPU time. Use it only if parts of a screen flicker with old pictures.
- After a loss: "Freeze" stops the damaged strip until a keyframe arrives. "Smear" keeps it moving, with damaged
  parts until the keyframe. While it smears, ScreenPane asks the Mac for a keyframe again every 0.5 s.

## Stats panel
- Yellow means a value is above a warning line: packet loss above 1%, decode time above 16.7 ms, CPU above 90%,
  or packets dropped on the Frame.
- Bandwidth goes up and down: the Mac sends only the parts of the screen that change.
- CPU: all lines are a share of the whole Frame (100% = every core busy), except "busiest fast core".
- On the USB cable, the Wi-Fi charts say "not used". The Frame still uses Wi-Fi for other things, so the Wi-Fi
  driver line is not about the stream there.

## Known problems
- With two displays, the Mac can keep a display mode you chose before for display 1 (for example 2624x1696). The
  Mac does not take a new size from ScreenPane during a session with two displays. Choose the size again in the
  Mac's Displays settings.
- With two displays, the Mac sends at most about 30 pictures per second for each display.
- On Wi-Fi: see "Two ways to connect".
