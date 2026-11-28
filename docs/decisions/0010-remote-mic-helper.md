# 0010 The Frame's microphone on the Mac: our own small helper

Status: built 2026-11-27; changed 2026-11-28 (the driver, after the echo). To accept after the user's tests (the
driver installed, Google Meet).

User decisions (2026-11-27):
- "build a small Mac helper with a virtual microphone ... alongside Screen Sharing", reusable by Bismon;
  options go in the XR menu, not on the command line.
- "don't reinvent the wheel unless this is very easy to do".
- "who wants to connect must be accepted, then some sort of key is exchanged and the client saves that"; "we want
  the mic to only appear if a client connects and then disappears once the client goes away".
- The helper lives in its own repository, <https://github.com/zipleen/network-microphone> (moved there by the user,
  2026-11-28), notarized with the user's account (the user's test on another Mac worked).
- 2026-11-28, after hearing their own voice: "bundle the app with the driver, then when it runs ask the user to
  install the driver (and have a button to uninstall as well explaining where it is and what it is for)".

## Context
- Apple's Screen Sharing takes microphone sound but drops it on the Mac (`docs/m3-research.md`, "Microphone:
  Frame to Mac"). So the sound needs its own path and a virtual microphone on the Mac.
- A Screen Sharing session has one audio stream: the Mac's sound must keep working next to the microphone.

## Existing projects (read from their web pages on 2026-11-27; code not downloaded or audited)

| Project | License | Fit |
|---|---|---|
| [Ech0](https://github.com/Netscale1/Ech0) | Apache-2.0 | Closest: Mac receiver, virtual mic, pairing code, encrypted TCP. Sender is Windows only. 0 stars, not notarized. |
| [macrdp](https://github.com/clintcan/macrdp) | MIT or Apache-2.0 | RDP server for Mac with a mic driver fed by shared memory (experimental). Mic only over a full RDP session. |
| [CamMicLink driver](https://github.com/oscarzhoud/cammiclink-microphone-driver) | MIT | Driver only (same loopback design as our driver). One commit. |
| [roc-vad](https://github.com/roc-streaming/roc-vad) | MPL-2.0 | Driver and network receiver, Linux senders exist. No encryption or pairing found. |
| [mac-virtual-mic-bridge](https://github.com/marcohefti/mac-virtual-mic-bridge) | none found | Local microphone only. |
| [hush](https://github.com/timschmolka/hush) | MIT | A driver (installed with sudo) whose mic is silent. |
| BlackHole | GPL-3.0 | Not used (license rule). |

None has a Linux or iPhone sender with pairing, so that part is ours in any case. The Mac side was small enough to
write (about 1200 lines of Swift, 450 of C). We copied no code.

## Decision

### Parts
- **Remote Mic** (the helper's repository): a menu bar app (Swift, no dependencies), its protocol (`PROTOCOL.md`),
  its HAL driver (C), tests. Nothing in it knows ScreenPane. (Built in `mac/mic-helper/` here until 2026-11-28.)
- `crates/screenpane-mic`: the client in Rust. `apps/screenpane/src/mic.rs` and the menu's Mic tab use it.
- `vendor/pippin` is not touched: this is not Apple's protocol.

### The virtual microphone: a driver, installed by the app
**Why.** The first version made the microphone without a driver (below). With Screen Sharing carrying the Mac's
sound, the user heard their own voice on the Frame. Measured during that session (2026-11-28): a capture of all the
Mac's sound carried the microphone signal (correlation 1.00, same level). Apple's capture runs in `avconferenced`
through a device that other processes cannot see (probably a process tap: unverified).

**The driver** (an AudioServerPlugIn) shows the input "Remote Microphone" and a hidden control device. The app hands
it each 10 ms of audio as a custom property (`'rmfd'`, CFData of float samples); the driver puts it in the
microphone's buffer about 25 ms ahead. **Nothing is played on the Mac**, so no capture of the Mac's sound can carry
it. The first version of the driver took the audio from a hidden output device: a capture of all processes' sound
could still have heard that, so it was replaced before anyone installed it.

The app carries the driver, offers to install it at the first start, and has install, update and uninstall in its
menu (macOS asks for an administrator password; Core Audio restarts). Tested: the driver in its test harness, which
loads it without installing. **Not tested yet: installed on a Mac.**

Why not shared memory between helper and driver: audio plug-ins run sandboxed inside Core Audio's process; a custom
property needs no extra access.

**Without the driver** (kept for Macs where nobody can install one): the helper plays the audio from its own process,
muted, captures only itself (Core Audio process tap, macOS 14.2+) and publishes a public aggregate device. Measured
on macOS 27.0.1:
- Another process records the sound at the level sent (440 Hz, 0.1414 rms for an amplitude of 0.2).
- A capture of **all** system audio **hears it** (the echo above).
- After a forced kill the device and the tap stay; the helper removes them at its next start.
- A recorder whose microphone permission read "denied" still got the sound (reason unverified).

### The microphone appears only while a device is connected
The helper makes the microphone when a session's first audio arrives and removes it at BYE or after 10 s of silence.
The driver shows it only while pieces of audio arrive (it goes after 2 s without one, if the app ended). A call app
may switch to another microphone when it disappears.

### Protocol (`PROTOCOL.md` of the helper)
- UDP port 47900, 10 ms frames of 48 kHz mono 16-bit PCM (about 800 kbit/s), no codec delay, easy to implement.
- A jitter buffer in the helper (target 40 ms, grows after an underrun), lost frames replaced by a quieter copy of
  the last one, playback speed within 0.5% to follow the sender's clock.
- Pairing: the client asks, the user clicks **Allow** on the Mac, then types the Mac's 8-character code on the
  client. X25519, then the code stretched with PBKDF2 (600 000 rounds) and bound to both public keys. Apple's
  CryptoKit has no password-authenticated key exchange; with a 40-bit code, one client and 2 minutes, breaking the
  exchange is not practical.
- Every session derives new keys from both sides' random numbers; audio and status are ChaCha20-Poly1305. One
  device sends at a time.

### Keys
- Mac: one generic password item per paired device in the login Keychain.
- Frame: in memory; saved only with a PIN, in the vault of ADR 0008 (`m1 <host> <salt> <nonce> <sealed>`, the host
  bound as associated data). The PIN of a saved password is tried first. **This adds a second exception to the
  secrets rule in AGENTS.md** ("the only exception: saved Mac passwords").

### Capture on the Frame
`parec` (PipeWire's PulseAudio side), default source. Measured on the Frame: `parec` gives 10 ms chunks;
`pw-record` writes 4096-byte chunks (about 40 ms) unless wrapped in `stdbuf`. While a capture stream exists,
SteamOS's WirePlumber script turns on its microphone filters (noise suppression, echo cancellation, EQ:
`/etc/wireplumber/scripts/microphone-tracker.lua`), so we get them for free. No new build dependency. The microphone
is recorded only while the switch is on, the Mac is connected, and the helper answers.

### Tests so far (2026-11-27)
- Test client to test helper on the Mac: pairing (a wrong code refused), the virtual microphone appears only while
  connected, 440 Hz recorded without a single glitch.
- Frame to the Mac over Wi-Fi, test tone: 30 s without lost frames or gaps; details in `docs/testing.md`.
- 2026-11-28, headset: the voice arrived; echo without the driver.
- Open: the driver installed (no echo?), Google Meet.

## Consequences
- The Mac needs the helper running (it can start at login). macOS 14.2 or later.
- About 800 kbit/s upstream on the Wi-Fi next to the video.
- Delay (unmeasured end to end): capture 10 ms + network + about 40 ms buffer + the Mac's audio buffers.
- The helper's license is AGPL-3.0-or-later (its file headers). Another app that **copies** its code takes on that
  license; an app that only speaks the protocol does not. The user, as the owner, can choose another license.
- New Rust dependencies (MIT or Apache-2.0; x25519-dalek BSD-3-Clause): x25519-dalek, hkdf, hmac, pbkdf2, sha2.
