# M3 research (2026-11-23)

What we found for M3 (menus, keyboard and mouse, two screens). The decisions are in ADRs 0004 (menus),
0005 (keyboard and mouse) and 0006 (two screens). This file keeps the facts that are not in an ADR.

## pippin (vendor/pippin, pinned at 5f3cc89)
- **One decoder for all tiles.** pippin feeds every tile's access units to ONE decoder, one access unit at a
  time, in cross-tile decode order (`src/session/media.rs`, `access_unit`, near the `dump` write). The tiles
  are one coded sequence in one DPB: a P picture on one tile references pictures of the others, and IDRs come
  only on the base tile (comment on `awaiting_idr` in the same file). The tile number of a picture comes from
  `origin`, filled from the RTP side.
  - Our clip mode (`screenpane-decode`, `ClipPlayer`) differs: one decoder per tile, which works for our
    independent test streams only. For real Apple streams, use one decoder, like pippin.
  - `PIPPIN_DUMP_HEVC` writes every access unit to one file, but without tile numbers. So a dump can be decoded
    again, but its tiles cannot be placed. Fix: pippin branch `pr/dump-index` (an index file).
- **Cursor.** The host sends cursor shapes (`Event::Cursor`) and pippin draws the cursor locally. Unverified:
  whether the host also sends the cursor position, or draws it into the video, when the Mac's own mouse moves
  it. This decides whether "use the Mac's own mouse" works (ADR 0005). Needs a live test.
- Display size cap, fixed media ports, `SessionMode::Alt`, display list: see ADR 0006.
- Keyboard API and keymap: see ADR 0005.

## Frame (checked over ssh, 2026-11-23)
- evdev devices readable by `steamos` without root; libxkbcommon and the xkb data are there; `bluetoothctl`
  is there, nothing paired. Details: ADR 0005.
- `XR_KHR_composition_layer_cylinder` on the Frame's SteamVR: not checked yet.

## Build container (2026-11-23)
- Mesa lavapipe works ("llvmpipe (LLVM 19.1.7)"), so GPU tests run without a GPU. Added to
  `docker/Dockerfile`: `mesa-vulkan-drivers`, `libxkbcommon-dev` (`vulkan-tools` was already there).

## Test results (2026-11-23)
- `tools/container.sh test`: all pass. The GPU test ran on lavapipe ("llvmpipe (LLVM 19.1.7, 128 bits)"); GPU
  time for one 1920x1088 update (upload + convert + copy): 66-112 ms.
- On the Frame (`SCREENPANE_REQUIRE_GPU=1 cargo test -p screenpane-render -p screenpane-decode -p
  screenpane-input`): all pass on "Turnip Adreno (TM) 750". GPU time for the same update: 1.24 ms.
- **Chroma offset.** The shader subtracted 0.5 from Cb/Cr, as pippin's `src/ui/render.rs` does. Neutral 8-bit
  chroma is code 128 (128/255 = 0.50196), so black came out as RGB (1, 0, 1): grey had about 1 level of magenta.
  Found by `cpu::tests`. Our shader and CPU reference now use 128/255. Possible pippin PR (`docs/upstream/pull-requests.md`).
- **Turnip crash on teardown.** Destroying the last `VkInstance` lets the Vulkan loader unload the driver. With
  Turnip, a thread that used Vulkan then crashes when it exits (SIGSEGV in `__nptl_deallocate_tsd`). lavapipe does
  not crash. `Headless` does not destroy its instance. The app (`screenpane-xr`) never destroys its instance.

## First headset runs (2026-11-23, user)
- Clips: picture "looks ok", pointer correct, sharp. Scrolling text looks like it lacks frame rate (not measured).
- Live Mac (Mac mini, framebuffer 5120x2880): connected, canvas 3840x2160 in 4 tiles, about 60 pictures/s per tile
  with short drops on one tile (17-41/s for a second). "It looks good", less sharp than expected (the user was not
  wearing glasses).
- Controller profile: SteamVR maps the Frame controllers to `/interaction_profiles/oculus/touch_controller` (right
  hand; left "none" in this run).
- Clicks were very hard: the press moved the pointer. Cause: the hand moves while the finger pulls the trigger,
  and `Pointer` sent the press at the raw (unsmoothed) aim point. Fix (2026-11-23, `screenpane-input`): the pointer
  freezes when the trigger passes 0.15 (analog `trigger/value`), at its position 0.1 s before; it follows again
  after 3 cm (a drag), and stays 0.3 s after a release (double click). A One Euro filter (min cutoff 1 Hz,
  beta 4) replaces the moving average. Values are starting points, not tuned in the headset yet.
- Curtain: in a shared session the Mac's own display showed a lock screen (curtain), so the Mac's own keyboard
  and mouse could not be used. pippin had no curtain control; added `Session::set_curtain` (msg 12, layout from
  rootshell-vnc, MIT) on our pippin branch (ADR 0007), and `--curtain on|off`. Whether `off` works in High
  Performance mode is unverified.
- Blend modes on the Frame's SteamVR: `[OPAQUE, ALPHA_BLEND]`. Passthrough (`--background passthrough`, the
  default) uses ALPHA_BLEND with a transparent projection layer, as f1frame does. Not yet seen in the headset.

## Unattended runs on the Frame (2026-11-24)
- `XR_KHR_composition_layer_cylinder`: not available on the Frame's SteamVR 2.18.2. A curved screen would need our
  own rendering (a projection layer), not a compositor layer.
- `--layout dual` with the clips (one 3840x2160 canvas on two panels): runs, 4.3-4.7 ms GPU per frame as before.
- Audio: pippin's AAC-ELD decoder (libfdk-aac 2.0.3) and player (cpal, PipeWire 1.6.8 through ALSA) start from an
  ssh session. Live sound not heard yet.
- Mac cursor shapes are drawn with their hotspot on the pointer; shape pixels are taken as canvas pixels
  (unverified: check the size against the Mac's own cursor live).
- Reconnect: pippin's policy (`ui/reconnect.rs`, compiled unchanged by the shim): 1 s, doubling to 30 s, give up
  after 10 minutes without video. Not tested live yet.

## First live use from the library (user, 2026-11-24)
- Works end to end from the Steam library; Bluetooth and USB keyboard and mouse work; passthrough is useful to find
  the keyboard; pointing and clicking on the Mac works; picture "looks perfect now".
- Problems and fixes (2026-11-24, not yet checked in the headset):
  - Wrong characters (`'` typed as `-`): the keyboard layout was xkb's default (US); the keyboard is Portuguese.
    Fix: layout list in the menu (Input tab, and Connect page Options), applied live, saved.
  - Menu buttons never clicked: egui counts a click only if the pointer stays put; the menu used the raw ray.
    Fix: the menu has its own steady pointer (freeze on trigger pull, tremor filter) and a cursor dot.
  - Stick scrolling slow (20 clicks/s): now up to 60/s, curved; mouse wheel 3 clicks per notch; reverse option;
    speed factor in the Input tab.
  - Mac pointer "so small": shape pixels were taken as canvas pixels; default scale now 2, Pointer
    Smaller/Bigger in the menu (so the shapes are likely in points, unverified).
  - The Mac's own display stayed black: curtain on (the default); "Show" is in the menu's Mac tab (the menu could
    not be clicked before).
  - Wanted: a button to grow the screen: Smaller/Bigger and Closer/Farther in the Display tab.
  - Wanted: saved Macs, saved passwords, advanced options: Connect page tabs Saved and Options; passwords
    encrypted with a PIN (ADR 0008).
- Steam's "quit / resume" menu at every start (f1frame too): SteamVR's logs (`vrwebhelper_systemui.txt`,
  2026-11-24 01:32) show the order: Steam starts the app and makes its in-game overlay (01:32:24.9); the app becomes
  the scene app (01:32:29.2); Steam at once shows its own game menu for the app (`gamepadui.frame.menu`) in the
  dashboard, which was still open from the library; it hides only on "Resume" (`HideDashboard return_to_game`,
  01:32:34.9). So it is Steam's behaviour for a non-Steam shortcut started from the open dashboard, not our app.
  OpenXR has no call to close the dashboard. Unverified: whether real Steam VR games skip it.
- The run log confirmed the layout cause: `keyboard layout: English (US)` with an Apple Magic Keyboard.
- xkb has no `es(mac)` layout (container and Frame): the menu list has Latin America instead.
- Open: some letters seemed to be missing in the user's typed text ("he" for "the"); maybe the user, maybe dropped
  key events. Check with the layout fixed.

## Stats, two displays, the Mac's own display, sound (2026-11-24)
- The user: the picture got "very bad"; maybe the Frame's CPU cannot decode fast enough. New stats panel (menu Mac
  tab, `--stats-panel`): the last minute of bandwidth, frames per second (shown, slowest tile), decode time (avg,
  worst, 16.7 ms line), CPU (Frame, busiest fast core, ScreenPane), packet loss, keyframe requests and resends,
  round trip and frozen time, audio packets. Source: pippin's per-second metrics line (`stats_json`, a file in
  `$XDG_RUNTIME_DIR`) and `/proc/stat`. Note: pippin decodes all four tiles with ONE decoder in turn
  (`session/media.rs`), so at 4K 60 fps it decodes 240 tile pictures per second; the decode chart shows the cost.
- Two screens were one wide display: with "Two" the Mac answered a 3840x1080 canvas (32:9 at a quarter of the
  pixels asked). rootshell-vnc (MIT, `TransportSession.sendAppleVirtualDisplaySize`) asks for up to two virtual
  displays in one SetDisplayConfiguration, with identifiers 7 + index and origin x = width x index. If the client
  sends SetDisplay before the first media message, the Mac makes two video receivers; without it, it "combines
  the desktops into that receiver" (its comment). ScreenPane now asks for two 4K displays that way (pippin
  `resize_displays`, commit 7774240) and shows the combined canvas on two panels. What the Mac sends back is not
  seen yet. Update 2026-11-27: wrong (one stream, cut in half on the Frame); see ADR 0009.
- The Mac's own display stayed black with curtain "Show". Two causes are possible: (1) the attributes field
  (0x7E) of our display info was 4 (copied from Screen Sharing.app); rootshell-vnc sends 0, and the user says
  High Performance mode in it keeps the Mac usable; ScreenPane now sends 0 by default
  (`--virtual-display-attributes`; unverified what the bits mean). (2) The host may refuse the curtain command:
  DisplayInfo2 screen flags say so (0x02 curtain can be changed, 0x04 on the Mac's own display, as rootshell-vnc
  reads them); pippin now logs them and the menu's Mac tab shows "The Mac says: ...".
- Sound: no "no sound" warning in the logs and no PipeWire stream from ScreenPane during a 60 s watch on the
  Frame. pippin had no audio counters; it now has audio_pps, audio_bytes_ps, audio_sound_ps (commit 90b9707),
  in the stats panel's Audio chart: packets received vs packets with sound tells "the Mac sends nothing" apart
  from "it plays silence" and "we drop it".

## HDR (2026-11-24)
Source for the protocol: `../shellhop/docs/vnc-hdr.md` (rootshell-vnc, MIT; tested by the user on 2026-11-24).
- How the Mac streams HDR: High Performance with a virtual display; the client sends the display configuration
  (command 29) again with mode flag 0x1 on every mode record (the last 4 bytes of the 28-byte mode). The Mac then
  starts a new media generation: AVC type-1 video flags 0x03 (bit 0x02 = HDR), and the next screen offer from the
  client says HDR (protobuf field 9 = 9). Result: 10-bit HEVC, PQ (SMPTE ST 2084), P3 primaries.
- Confirmed there too: display attribute 4 blanks the remote Mac's screen. ScreenPane sends 0 since 2026-11-24.
- Can the Frame show it? Probably not usefully (unverified, the Frame was offline when we wanted to check):
  - The panels are 2160x2160 LCDs per eye; no source gives HDR, peak brightness or local dimming
    (vr.org/steam-frame-specs, developer.valvesoftware.com/wiki/Steam_Frame). An LCD without local dimming cannot
    show HDR's highlights or blacks.
  - OpenXR has no standard HDR colour space for layers; whether SteamVR on the Frame takes 10-bit or float
    swapchains, and what it does with values above 1.0, is not checked (`screenpane xr -v` logs the formats).
  - Cost: 10-bit 4:4:4 HEVC is decoded in software on the Frame, by one decoder for all tiles, and decoding may
    already be the limit (check the stats panel). More bits per pixel also means more bandwidth (amount unverified).
  - What HDR could still give on an SDR panel: P3 colours and less banding, after tone mapping on our GPU.
- Checked on the Frame (2026-11-24):
  - SteamVR swapchain formats (`screenpane xr -v`): 43 R8G8B8A8_SRGB, 50 B8G8R8A8_SRGB, 64 A2B10G10R10_UNORM,
    97 R16G16B16A16_SFLOAT, 106 R32G32B32_SFLOAT, 109 R32G32B32A32_SFLOAT, and depth formats. So 10-bit and
    half-float layers are accepted. OpenXR gives no way to say a layer is HDR or which colour space it uses; what
    SteamVR does with float values above 1.0 is not known (probably clipped or tone mapped: unverified).
  - The panel: one MIPI DSI output, `card0-DSI-1: 2*2160x2160_120` (both eyes), no EDID (DSI panels have none),
    and one backlight control (`/sys/class/backlight/ae94000.dsi.0`, 0-459, at 257). One global backlight: no
    local dimming zones are exposed, so no HDR-style contrast.
  - Vulkan on the Frame has VK_EXT_hdr_metadata and VK_EXT_swapchain_colorspace: generic Mesa (Turnip) window
    system extensions, not a sign that the panel does HDR. SteamVR's settings and logs mention no HDR.
  - Conclusion: the Frame cannot show HDR. A 10-bit layer (format 64) could only reduce banding.
- Decision for now: no HDR. Look again if the decode time has room to spare, if SteamVR takes HDR swapchains, or
  for a Frame with an HDR panel. The work: mode flag in pippin's display info, the HDR bit in the screen offer,
  10-bit planes in our converter, and a PQ-to-panel tone-mapping shader.

## Steam's game menu at start (2026-11-24)
- Cause (SteamVR logs, reproduced with `steam steam://rungameid/<id>`): when a non-Steam shortcut starts, Steam
  itself opens the dashboard (`ShowDashboardOverlay ... "onShowOverlayRequestFromSteam"`, three times), and about
  0.3 s after the app's XR session starts it shows the app's game menu there (`gamepadui.frame.menu`, Resume /
  Quit). The dashboard then stays open until the user presses Resume. Same for f1frame (it has `OpenVR: 1` in
  `shortcuts.vdf`, so that flag is not the fix).
- OpenXR has no call to close the dashboard. SteamVR's own tool does: `/opt/steamvr/bin/linuxarm64/vrcmd
  --hidedashboard` (run with `LD_LIBRARY_PATH` set to its folder). It logs `[HideDashboard] vrcmd ... Hiding`;
  when already hidden, `already hidden. skipping`.
- A workaround that ran `vrcmd --hidedashboard` after the start was built and then removed (user, 2026-11-24:
  not wanted). The menu still shows at start; the cause above stays open.

## SteamOS Devkit Client (2026-11-24)
Sources: github.com/oatmealdome/steamos-devkit (fork README), partner.steamgames.com/doc/steamdeck/loadgames,
partner.steamgames.com/doc/steamhardware/steamframe/loadgames. Valve's upstream repo (gitlab.steamos.cloud) could
not be read (blocked).
- What it is: Valve's tool to copy a build from a development PC to a SteamOS device and start it. It works with the
  Frame: Developer Mode on (Settings > System), Settings > Developer > "Pair new host", then Register in the
  client and confirm on the headset. Uploads use rsync over ssh, discovery uses mDNS ("Add by IP" also works).
- Result on the device: the files plus a library entry "Library > Non-Steam > Devkit Game: <name>". Runtime choice
  for a Linux arm64 binary: "Steam Linux Runtime 3.0 ARM64 (Sniper)". Not stated: whether it starts in VR, whether
  Steam's game menu still opens at start, reboot persistence.
- It is a GUI (Python, pyimgui: `client/devkit-gui.py`); no command-line upload is documented. The provided Linux
  pyimgui wheels are x86_64 only, so a Raspberry Pi (arm64) container would have to build pyimgui and run a display
  (for example VNC), with host networking for mDNS. The oatmealdome fork adds macOS support (pyimgui built from
  git), so the client can run on the Mac directly. Licence: MIT (fork page; upstream not checked).
- It is not a package and not distribution: like our `tools/install-frame.sh`, it puts files on one paired device.
  Shipping through Steam to other people needs a Steamworks app ID (a partner account) and an upload of builds to
  its depots with SteamPipe (steamcmd) (partner.steamgames.com/doc/sdk/uploading); not looked at further.
- What it could still give us: the official arm64 runtime container (Sniper) instead of the bare system, and
  Valve's supported install path instead of `steamos-add-to-steam`.

## Microphone: Frame to Mac (2026-11-27)
Question (user): can the Frame's microphone reach the Mac, for video calls?
- Apple's viewer can do it (verified in the binary, macOS 27.0.1): Screen Sharing.app has the menu item
  "Mute Microphone", the string "Microphone not available", and the methods `audioChatSupported`,
  `audioChatEnabled`, `toggleAudioChat:`, `setAudioChatMuted:`. Apple calls it "audio chat". Apple's public
  page on High Performance mentions only stereo audio from the Mac (support.apple.com/guide/remote-desktop/apdf8e09f5a9).
- Mac side: `ScreensharingAgent` logs "audio direction set to %ld" and "config direction = %ld expect %ld";
  `screensharingd` asked TCC for `kTCCServiceMicrophone` at connect (`server-2displays.txt`). Where the sound
  comes out on the Mac (a virtual microphone device?) is unverified.
- In the two-display capture (`viewer-2displays.txt`, `server-2displays.txt`; microphone off): the viewer logs
  `enable microphone 0`; its audio stream is `vcMediaStreamDirection = 2` and the Mac's is `1` (in AVConference
  1 is probably send and 2 receive: unverified). Both use AAC-ELD (codec type 16), stereo, payload type 101,
  UDP 5900. The 0x1c message has a flags field (`message flags 0x0`); a microphone flag there is possible.
- Not known: what the viewer changes when the microphone is on (the audio offer, the 0x1c flags, or a separate
  message). pippin's audio offer (`offers.rs`, `media_blob`) has six fields we send as 0 or fixed; rootshell-vnc
  (MIT) has no microphone support.
- What ScreenPane would need: (1) the switch the Mac expects; (2) the Frame's microphone from PipeWire, encoded
  as AAC-ELD with libfdk-aac (pippin already loads it at run time to decode; it also encodes), sent as SRTP on
  the audio stream with our audio keys.
- Next step: a capture with the microphone on. On the MacBook, Screen Sharing to the Mac mini in High
  Performance, unmute the microphone, speak for a few seconds; `log stream --info --debug` on both Macs, as for
  the two-display capture. Compare with the capture above: `message flags`, audio offer length,
  `vcMediaStreamDirection`, "audio direction set to".
- Update (user, same day): in a normal High Performance session, Screen Sharing.app shows no microphone item,
  and the Mac gets no new input device in Sound settings. The app's other strings point to FaceTime: "App was
  launched by FaceTime", `isAFaceTimeWindow`, `faceTimeCallWindow`, and `audioCallIDDict` in the log. So "audio
  chat" is most likely for screen sharing started from a FaceTime or Messages call (where the call carries the
  voice), not for a plain High Performance session (unverified). No capture with the microphone on is possible
  from a normal session. For now: no microphone in ScreenPane; for calls, use a headset paired with the Mac.
- Capture with one display (`viewer-mic.txt`, `server-mic.txt`, user, 2026-11-27 15:30): still no
  `enable microphone 1` and no two-way audio (viewer direction 2, Mac 1). The 'microphone' menu image in the
  viewer log is the Edit menu's "Start Dictation…". The offer flags are 0x5 with one display and 0x7 with two
  (0x2: the second video stream); the answer flags were 0x1 (0x0 before; meaning unknown). The Mac's
  `kTCCServiceMicrophone` requests happen in every session, also without a microphone. Conclusion stays: no
  microphone path in a High Performance session.
- Mac side, disassembled (`ScreensharingAgent`, arm64e, macOS 27.0.1, `-[SSUDPSender sendToRemoteAddress:...]`):
  the audio stream's configuration comes from `[audioAnswerNegotiator generateMediaStreamConfigurationWithError:]`,
  the AVConference negotiator's answer to the viewer's audio offer. Then the agent sets the SRTP keys, reads
  `direction`, and if it is not 1 it only logs "audio direction set to %ld" and goes on to
  `createAVCAudioStreamWithRemoteAddress:...audioConfig:`. So the direction is not fixed by the agent: an
  offer the negotiator answers with another direction would give a two-way stream (unverified). Not known:
  which offer field gives that, and where the Mac would play what it receives (probably its speakers, through
  AVConference's render sink, not a microphone device that a call app can use).

### Microphone experiment on the Mac VM (2026-11-27)
Source: AVConference.framework read at run time (ObjC runtime, `+[AVCMediaStreamNegotiatorSettings
negotiatorSettingsForMode:deviceRole:options:errorString:]`), and three connections from the build container
to this Mac (macOS 27.0.1 VM) with `log stream` on the Mac.
- Negotiator modes (role 1 = offerer, the viewer; role 2 = answerer, the Mac): 1 iPadCompanion, 2
  AirplayMirroring, 3 RemoteCamera, 4 **RemoteMic** (viewer direction 1 = send, audio capture source 2; Mac
  direction 2 = receive, audio render sink 2, mono), 5 CoreDeviceScreenSharing, 6 CoreDeviceSystemAudio,
  7 RemoteDesktopScreenSharing (our video), 8 RemoteDesktopSystemAudio (our audio: Mac sends), 9
  NearbyScreenSharing, 10 NearbySystemAudio, 11 LiveVoiceAmplifier, 12/13 CompositorServices, 14
  ImmersiveAudio, 16 **CoreDeviceMic** (like 4, render sink 1).
- With our audio offer in mode 4 (experiment: `PIPPIN_AUDIO_MODE=4`, not committed), the Mac accepts it:
  "audio direction set to 2", an AVCAudioStream with `vcMediaStreamDirection = 2`, `AudioRenderSink = 2`,
  one channel, and it starts. Video works as before. The Mac then sends no sound to us: one audio stream only.
- No new audio device appeared on the Mac during the session (CoreAudio device list every second): only "Apple
  Virtual Sound Device". We sent no audio yet (only pippin's heartbeat packets).
- Open: what the Mac does with received audio (render sink 2: its speakers, or an input device that appears
  when audio flows?). Next step: send real audio (AAC-ELD, mono, with libfdk-aac) in mode 4 and watch the
  Mac's audio devices and logs.
- Tone test (same day, from the Frame; experiment code in pippin's working tree, not committed: `PIPPIN_MIC_TONE`,
  an AAC-ELD encoder with libfdk-aac, `mic_tone` in `media.rs`). The Mac's media daemon (`avconferenced`, logs
  read with `log show`) negotiated payload 101, AAC-ELD 48 kHz mono, 480 samples per packet, no SBR (from the
  Frame; from the container, without libfdk-aac, it was payload 104). First try with payload 104: all packets
  refused ("VTP received message with mismatched payload"). With payload 101: no refusals, and its audio relay
  counted 8444 blocks relayed (all packets, decoded).
- But nothing on the Mac takes the sound: the relay's client side stays silent (power -120 dB), "Relay IO is
  not started" / "relay IO is nil" at the end, "VCAudioRelayIO ... Callback function not registered". The
  receive side is a `VCAudioHALPluginRemoteDeviceInfo` (render sink 2): the program that owns the stream
  must attach a HAL audio device to the relay (as Continuity does). `ScreensharingAgent` does not, so no
  input device appears (CoreAudio device list unchanged).
- Conclusion: Apple's Screen Sharing gets the microphone sound to the Mac but drops it there. A microphone for
  call apps needs a program on the Mac with a virtual audio device (plan B, the user's idea: a small helper
  app with a HAL plugin, fed by ScreenPane over the network).
- Built (2026-11-27): the helper (now <https://github.com/zipleen/network-microphone>) and the sender in ScreenPane.
  See ADR 0010.

Curtain, real screen and virtual screen: all facts are now in `docs/curtain.md` (2026-12-08).
