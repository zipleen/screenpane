# Remote Mic

Use the microphone of another device (a headset, a phone, a tablet) as a microphone of your Mac, over your local
network. Call apps (for example Google Meet in a browser) see an input called **Remote Microphone**.

- A menu bar app. No driver and no administrator password in the normal setup.
- A device connects only after you click **Allow** on the Mac and type the Mac's code on the device. Both keep a
  key; everything is encrypted.
- The microphone exists only while a device is connected.
- It does not depend on any particular client. The protocol is in [PROTOCOL.md](PROTOCOL.md); how to add it to an
  app is in [INTEGRATING.md](INTEGRATING.md).

State (2026-11-27): works with a test client on macOS 27 (Apple silicon VM), on the same Mac and from a Linux
headset over Wi-Fi (a test tone). A voice from a real microphone and call apps: see "Not tested".

## Needs
- macOS 14.2 or later.
- To build: Xcode command line tools (`xcode-select --install`).
- The device and the Mac on the same network. UDP port 47900 to the Mac.

## Build

```sh
./build.sh test
```

Output: `~/Library/Caches/remote-mic-build/` (`REMOTE_MIC_BUILD` changes it; do not use a shared or network
folder). The app is signed with your "Apple Development" certificate if there is one, else ad-hoc.

## Install
1. Copy the app:

```sh
ditto "$HOME/Library/Caches/remote-mic-build/Remote Mic.app" "/Applications/Remote Mic.app"
```

2. Open it (it shows a microphone icon in the menu bar, not in the Dock):

```sh
open "/Applications/Remote Mic.app"
```

3. If macOS asks, allow **Local Network** access, incoming connections (firewall) and **audio recording** (needed
   to turn the received sound into a microphone; the app records no other app).
4. In the menu, choose **Start at Login** if you want it always there.

## Use
1. On the device, choose to pair with this Mac.
2. On the Mac, click **Allow**. Type the code on the device.
3. Choose **Remote Microphone** in the call app (it appears while the device is connected).

The menu shows who is connected, whether an app is using the microphone, and the paired devices (with **Remove**).
An ad-hoc signed build asks for Keychain access again after each rebuild.

## The two ways to make the microphone

| | No driver (default) | Driver |
|---|---|---|
| Needs | nothing | administrator password, Core Audio restart |
| How | process tap + public aggregate device | AudioServerPlugIn in `/Library/Audio/Plug-Ins/HAL` |
| Other Mac programs that capture all system audio | **hear the voice** | do not |
| Tested | on one Mac (below) | test harness only |

Use the driver if you hear your own voice come back (for example through screen sharing with sound). The app uses it
when it is installed; restart Remote Mic after installing or removing it.

Measured without the driver on macOS 27.0.1 (2026-11-27): another program records the sound at the level sent; a
program that captures all system audio hears it too; after a forced kill the device stays until Remote Mic starts
again. A recorder whose microphone permission read "denied" still got the sound (run from a developer tool, reason
unverified).

Install the driver (you type your password; sound on the Mac stops for a moment):

```bash
sudo cp -R "$HOME/Library/Caches/remote-mic-build/RemoteMic.driver" /Library/Audio/Plug-Ins/HAL/
```

```bash
sudo killall coreaudiod
```

Remove it:

```bash
sudo rm -rf /Library/Audio/Plug-Ins/HAL/RemoteMic.driver
```

```bash
sudo killall coreaudiod
```

## Release (signed and notarized)
`notarize.sh` signs with your Developer ID, notarizes and staples. Read its first lines. Not tested yet.

## Tests
- `./build.sh test`: the driver (loaded without installing), the protocol's test vectors, replay protection, the
  jitter buffer.
- `remote-mic-test serve`: a helper for testing. It allows every request, prints the code, keeps nothing.
- `record-mic list`, and `record-mic 5 out.wav`: shows the audio devices, records the Remote Microphone and says
  what it heard. The terminal app may need microphone permission.
- A test client in Rust is in the ScreenPane repository: `crates/screenpane-mic/examples/mic-client.rs`.

## Troubleshooting
- Log:

```bash
log stream --predicate 'subsystem == "org.remotemic.helper"' --info
```

- "No answer from Remote Mic" on the device: is the app running? Is it the right address? Allow it in
  System Settings > Network > Firewall, and in Privacy & Security > Local Network.
- The microphone is silent: check the audio recording permission in Privacy & Security.
- Only one device at a time: the second one is told the Mac is busy.

## Not tested yet
A real voice; Google Meet in Chrome and Safari; the app's own windows used by a person; the driver installed on a
Mac; echo through screen sharing; macOS versions before
27; Intel Macs; the notarized release; "Start at Login".

## License
AGPL-3.0-or-later.
