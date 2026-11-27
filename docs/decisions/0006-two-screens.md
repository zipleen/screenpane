# 0006 Two screens: one wide canvas shown as two panels

Status: accepted 2026-11-24 (user asked for "the 1 or 2 screens" option). Option 1 built: `--layout dual`.
Replaced 2026-11-27 by ADR 0009 (two displays as Apple's viewer asks for them, two video streams).

## Context
- User, 2026-11-23: two 4K screens, for more space.
- pippin caps the display size at a 3840x2160 backing store (`DisplayRequest::MAX_BACKING`,
  `vendor/pippin/src/proto/messages.rs`), sent in SetDisplayConfiguration (fields 0x8A/0x8E). Whether the
  Mac accepts a larger request is unverified.
- One session per client machine: the media ports are fixed (pippin README, "Limitations").
- `SessionMode::Alt` logs in to a separate user session. It does not give a second display of the same
  desktop.
- The host sends a display layout with a list of displays (`DisplayLayout.displays`). Our M0 log showed
  "1 display(s)" at 1080p.
- visionOS Mac Virtual Display, for comparison: Wide (21:9) and Ultrawide (32:9) need macOS 15.2+ and visionOS
  2.2+. It shows one Mac display, made wider, not two displays (https://support.apple.com/118521,
  https://www.macrumors.com/2024/11/04/visionos-2-2-beta-ultrawide-mac-virtual-display/). Pixel counts
  (5120x1440, 10240x2880) are user reports, unverified
  (https://www.macrumors.com/2024/11/05/vision-pro-ultrawide-display/).

## Decision
Try these in order:
1. One wide canvas (for example 7680x2160) in one session, shown as two angled panels: two quad layers with
   different `imageRect`s of one swapchain. pippin change: `DisplayRequest::set_max_backing` (commit 8891dfc on
   our branch, ADR 0007). What the Mac accepts is still to test live.
2. Two sessions. Needs configurable media ports in pippin (upstream), and the Mac must allow two High
   Performance sessions at once (unverified; probably not).
3. One 4K canvas split over two panels. Easy, but no extra pixels. Use it only to test the layout code.

Update 2026-11-24: option 1 as first built (one 7680x2160 display) came back from the Mac as 3840x1080, one wide
display. Now: two virtual displays in one SetDisplayConfiguration, as rootshell-vnc (MIT) does (identifiers 7 and
8, side by side; `docs/m3-research.md`), shown as two panels of the combined canvas. To verify live.

The layout code is general: N panels on an arc, each a sub-rectangle of the canvas, hit test by yaw, and a
`Surface` trait so `Pointer` works with one screen or many (`screenpane-input`). App option
`--layout single|dual`. `XR_KHR_composition_layer_cylinder` is not available on the Frame's SteamVR (logged 2026-11-24), so a
curved panel would need our own rendering.

## Consequences
- Option 1 is the same as the visionOS approach (one wider display). A 7680x2160 canvas is twice the decode
  work: the 4K decode budget (`docs/spikes/decoder-spike.md`) must be measured again.
- Options 1 and 2 need pippin pull requests; the user opens them.
