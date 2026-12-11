<p align="center">
  <img src="assets/icon.svg" width="160" alt="ScreenPane icon: a smiling VR headset">
</p>

<h1 align="center">ScreenPane</h1>

<p align="center"><b>Your Mac's screen, floating in your Steam Frame.</b></p>

ScreenPane turns the Steam Frame into a big, sharp screen for your Mac. Put the headset on, choose your Mac, and work
on one or two 4K screens, flat or curved around you. It is a SteamVR overlay, so the screens also stay visible over
your VR games.

It uses the Screen Sharing that is already in macOS (High Performance mode), so there is **nothing to install on the
Mac**. Only the optional microphone needs a small helper app.

## What it does

**Screens**
- One or two Mac displays, up to 3840x2160 each, with full colour (4:4:4), so small text stays sharp.
- Two Macs at the same time, side by side.
- Flat, slightly curved, or curved all the way around you.
- Grab a screen to move it, resize it, or push it away. "Put in front of me" brings it back.
- Choose the Mac's resolution, from 1280x720 (big text) to 2560x1440 (more space, softer text).

**On top of SteamVR**
- The screens stay visible over other VR apps and games.
- A ScreenPane tab in the SteamVR dashboard: hide or show the screens, recentre, quit.

**Control**
- Point and click with the controllers. The pointer is steadied, so your hand can shake a little.
- A floating, full-size Mac keyboard: cmd, control, option, esc, the F keys, Home, End, Page Up and Down, Cut, Copy
  and Paste, and the Mac's own Mission Control, App Windows, Show Desktop and Apps keys.
- A Bluetooth or USB keyboard and mouse on the Frame, with the layout of your choice.

**Sound and clipboard**
- The Mac's sound plays in the headset.
- The headset's microphone works on the Mac, with the
  [Remote Mic helper](https://github.com/zipleen/network-microphone).
- With two Macs: copy on one, paste on the other.

**Privacy**
- The Mac's own display goes dark while you work: the Mac makes a virtual display for the headset.
- Passwords stay in memory. You can save one, encrypted with a PIN.

**Connection**
- Wi-Fi, or a USB cable for the best picture.
- Reconnects by itself, and has a stats panel with live charts.

## What you need
- A Steam Frame in Developer Mode.
- A Mac with Apple silicon and macOS 14 or later.
- A fast network. Wi-Fi on 6 GHz or a USB cable is best.

ScreenPane is made for the Steam Frame. Steam on a Windows PC is a goal, but it does not work there yet.

## Install
1. On the Mac, turn on **System Settings > General > Sharing > Screen Sharing**.
2. Download ScreenPane from the [releases page](https://github.com/zipleen/screenpane/releases).
3. Put it on the Frame, in one of these ways:
   - **With an app:** give the `.zip` to [Frameloader](https://www.frameloader.com/) or
     [Frame Control](https://github.com/saphid/frame-control). The start command is `launch.sh`.
   - **With ssh,** while Steam runs on the Frame:

     ```sh
     scp ScreenPane-*-steam-frame.tar.gz steamos@frame.local:
     ```

     ```sh
     ssh steamos@frame.local 'tar xzf ScreenPane-*-steam-frame.tar.gz && steamos-add-to-steam ~/ScreenPane/ScreenPane'
     ```

4. In the headset, start **ScreenPane** from the library. Choose "New Mac", type its address and your account, and
   connect.

To update, install the new version in the same way (with ssh, leave out `steamos-add-to-steam`). Your settings stay.
A SteamOS update needs nothing from you: ScreenPane brings its own video decoder.

<details>
<summary>Build it yourself on the Frame</summary>

The Frame needs Rust, clang, make and the ALSA headers. With Steam running on the Frame, run this on a computer that
can reach it with ssh:

```sh
git clone --recurse-submodules https://github.com/zipleen/screenpane.git
```

```sh
cd screenpane && tools/install-frame.sh
```

</details>

## Controls

| To do this | Left controller | Right controller |
|---|---|---|
| Click, drag | Trigger or bumper | Trigger or bumper |
| Right click | D-pad left or up | B or Y |
| Scroll | Stick | Stick |
| Open or close the menu | View button | Menu button |
| Show or hide the keyboard | D-pad right | X |
| Move a screen | Hold the grip | Hold the grip |
| Change its size | Grip + stick left/right | Grip + stick left/right |
| Change its distance | Grip + stick up/down | Grip + stick up/down |
| Put it back in front of you | Grip + stick click | Grip + stick click |

- The keyboard and the stats panel move with the grip too.
- To move the menu, point at the bar under it, hold the trigger and move it (as in SteamVR). "Put in front of me"
  puts it back below the screens.
- With a keyboard connected to the Frame, Ctrl+Alt+Super+Escape gives the keyboard and mouse back to SteamOS.
- To use ScreenPane while a game runs, turn on "Experimental overlay input overrides" in SteamVR's developer settings.
  Without it, the game gets your clicks too.

## Menu

The menu looks like the Steam Frame's own menus: a list of pages on the left, buttons drawn as outlines.

| Before you connect | While you are connected |
|---|---|
| ![The Your Macs page: one card for each saved Mac](docs/images/menu-your-macs.png) | ![The Screens page: screens, resolution, size, distance, height and curve](docs/images/menu-screens.png) |

**Before you connect**
- **Connect to a Mac:** type a new Mac by hand: name, address, account, and the options that are kept for it.
- **Your Macs:** one card for each saved Mac. A Mac on the USB cable gets its own card. Edit changes a saved Mac.
- **Login:** type the password, or only the PIN if you saved it. Use a long PIN: a short one is easy to guess for
  someone who has a copy of the file.
- **App settings:** the same for every Mac.

**While you are connected**
- **Screens:** one or two, resolution, size, distance, height, curve, and the angle of the second screen.
- **Macs:** "Add a Mac" for a second one.
- **Microphone:** switch the microphone on, and pair it with the helper on the Mac.
- **App settings:** pointer size, stats panel, scrolling, keyboard layout, and debug options.

**Quit ScreenPane** is at the bottom of the list.

**The keyboard.** Shift, control, option and cmd hold for the next key (blue while on); caps lock stays on.
Mission Control, App Windows, Show Desktop and Apps are the Mac's own keys: they work whatever shortcuts the Mac
has. App Switcher holds cmd: press it again (or an arrow) to move, Return to choose, Esc to cancel.

![The floating Mac keyboard, with the app switcher open](docs/images/keyboard.png)

## Wi-Fi or USB cable

**Wi-Fi** works everywhere, but it can lose packets, and the Mac does not send lost video again. Part of the screen
then freezes or smears until the Mac sends a full new picture. Usually this takes about 30 ms, sometimes up to 1.5 s.
You choose "Freeze" or "Smear" in App > Debug.

**A USB cable** from the Frame's USB-C port to the Mac lost no packets in our test: 60 pictures per second for 6
minutes. The Frame must be in devkit mode. The Mac needs no setup, and must be a real Mac, not a virtual machine.

<details>
<summary>The USB network stops after a while (a SteamOS bug)</summary>

The ADB service on the same USB port crashes when the computer does not speak ADB, and it takes the USB network down
with it. Turn ADB off only if you do not need it:
- Until the next reboot:

  ```sh
  ssh -t steamos@frame.local "sudo systemctl mask --runtime adbd.service adbd-pre.service && sudo systemctl reset-failed && sudo systemctl restart usb-gadget-init usb-ncm-gadget@usb0 usb-gadget"
  ```

- For good: `tools/frame-usb-network.sh`. To go back: `tools/frame-usb-network.sh undo`.

</details>

## Good to know
- The Frame cannot decode a display above 3840x2160. ScreenPane asks the Mac for a smaller size, and warns you if the
  Mac refuses.
- With two displays on one Mac, the Mac sends about 30 pictures per second for each. Change their size in the Mac's
  Displays settings, not in ScreenPane.
- The room or the SteamVR background behind the screens is a setting of the Frame, not of ScreenPane.
- In the stats panel, yellow means trouble: more than 1% lost packets, slow decoding, a busy CPU, or packets dropped on
  the Frame.
- Logs are in `~/.local/state/screenpane/` on the Frame. They never hold passwords or typed keys.

## For developers
ScreenPane is written in Rust. Start with [AGENTS.md](AGENTS.md), then [build and test](docs/testing.md) and
[why things are as they are](docs/decisions/README.md).

## Thanks and license
ScreenPane is built on [pippin](https://github.com/jonesy827/pippin), which speaks Apple's High Performance Screen
Sharing on Linux, and uses Valve's [OpenVR SDK](https://github.com/ValveSoftware/openvr) and
[FFmpeg](https://ffmpeg.org/).

License: [AGPL-3.0-or-later](LICENSE). The OpenVR SDK files keep [their own license](crates/screenpane-openvr/openvr/LICENSE).

ScreenPane is not made or supported by Apple or Valve.
