# Adding Remote Mic to an app

What an app (a client) must do so its device's microphone becomes the Mac's "Remote Microphone". The exact bytes are
in [PROTOCOL.md](PROTOCOL.md), with test vectors. There are two reference implementations:

| Language | Where | Covers |
|---|---|---|
| Rust (Linux) | ScreenPane, `crates/screenpane-mic` | the whole client, capture with PipeWire |
| Swift | this folder, `helper/Proto.swift` | messages and cryptography (the helper's side) |

An app that implements the protocol from this document does not take on this repository's license. Copying code from
it does (AGPL-3.0-or-later).

## What the user needs
Remote Mic running on the Mac ([README.md](README.md)), on the same network as the device.

## Checklist for a client

### 1. Find the helper
- Address: the Mac's host name or IP (the app usually knows it already). UDP port **47900**. No discovery.
- One UDP socket, connected to the helper.

### 2. Pair (once per Mac)
- [ ] A "Pair" action in the app's settings.
- [ ] Make an X25519 key pair. Send PAIR_HELLO (with a device name the user will recognise) every 500 ms.
- [ ] While PAIR_WAIT arrives, show "Click Allow on the Mac". Give up after 60 s; 5 s with no answer: "Remote Mic
      does not answer".
- [ ] On PAIR_CHALLENGE, ask the user for the code (8 characters; accept any case, spaces and `-`).
- [ ] Derive the keys (PBKDF2 takes a moment: not on the UI thread), send PAIR_PROOF.
- [ ] On PAIR_OK, check `helper_confirm`. Only then keep `helper_id`, `device_id`, `device_key`.
- [ ] ERROR "wrong code": let the user type again, same key pair. "refused" or "not now": start again.

### 3. Keep the key
- [ ] It is a secret: on Apple platforms, the Keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` fits).
      Elsewhere, encrypted. Never in logs, preferences or backups in clear text.
- [ ] "Forget pairing" removes it. (The Mac's menu removes its side.)

### 4. Stream
- [ ] An on/off switch the user sees; the microphone is recorded only while it is on and the helper answers.
- [ ] Send HELLO every 500 ms until WELCOME; check its `mac`, device id and your random number.
- [ ] Derive the session keys. Record 48 kHz mono 16-bit, 480 samples (10 ms) per AUDIO message; `seq` from 0.
- [ ] Send each frame as soon as it is recorded. Do not batch.
- [ ] Read STATUS (every 500 ms). Show: connected, "an app is listening" (flag bit 0), "the Mac's microphone does
      not work" (bit 1 clear).
- [ ] No STATUS for 3 s: stop and send HELLO again.
- [ ] ERROR "busy": another device sends; show it and try later. "unknown device": offer to pair again. Errors are
      not authenticated: never delete a key because of one.
- [ ] On stop (switch off, disconnect, app quits or goes to the background): send BYE two or three times. The Mac's
      microphone disappears.

### 5. Test
- [ ] Your crypto against the test vectors of PROTOCOL.md.
- [ ] Against a test helper on a Mac: `./build.sh`, then
      `remote-mic-test serve --seconds 60` (add `--null` to measure the sound without publishing a microphone).
- [ ] `record-mic 5 out.wav` on the Mac while your app sends.

## Notes for Apple platforms (Swift)
All cryptography is in the system:

| Protocol | API |
|---|---|
| X25519 | `CryptoKit`: `Curve25519.KeyAgreement` |
| SHA-256, HMAC, HKDF | `CryptoKit`: `SHA256`, `HMAC<SHA256>`, `HKDF<SHA256>` |
| PBKDF2-HMAC-SHA256 | `CommonCrypto`: `CCKeyDerivationPBKDF` |
| ChaCha20-Poly1305 | `CryptoKit`: `ChaChaPoly` (the 12-byte nonce of the protocol) |
| UDP | `Network`: `NWConnection` with `.udp` |
| Capture | `AVAudioEngine` input tap, converted with `AVAudioConverter` to 48 kHz mono `Int16`, cut into 480 samples |

These Apple points are not tested with this protocol:
- `Info.plist`: `NSMicrophoneUsageDescription`, and `NSLocalNetworkUsageDescription` (the first packet to the local
  network asks the user).
- `AVAudioSession` category `.playAndRecord` with mode `.voiceChat` gives the system's echo cancellation (useful
  when the app also plays the Mac's sound). Ask for a short IO buffer (about 10 ms).
- To keep sending in the background, the app needs the `audio` background mode; decide whether you want that.
- A VPN or tunnel inside the app must carry UDP to the Mac, or the microphone only works on the local network.
