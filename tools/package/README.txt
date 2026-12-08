ScreenPane: your Mac's screen in your Steam Frame
=================================================

On the Mac: turn on System Settings > General > Sharing > Screen Sharing.

Install, one of these:

1. With Frameloader (frameloader.com) or Frame Control, on a computer:
   give it the .zip file. The start command is launch.sh.

2. With ssh, with Steam running on the Frame:
     scp ScreenPane-*-steam-frame.tar.gz steamos@frame.local:
     ssh steamos@frame.local
     tar xzf ScreenPane-*-steam-frame.tar.gz
     steamos-add-to-steam ~/ScreenPane/ScreenPane

Then start ScreenPane from the library in the headset, choose "New Mac", and
type the Mac's address and your account.

To update: install the new version the same way (with ssh, only the first
three lines). Your settings are kept in ~/.config/screenpane.
Logs: ~/.local/state/screenpane

Source code: https://github.com/zipleen/screenpane
License: AGPL-3.0-or-later. The licenses folder has the licenses of all parts.
ScreenPane is not made or supported by Apple or Valve.
