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
    again, but its tiles cannot be placed. Fix: `docs/upstream/0001-dump-index.patch` (an index file).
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
  Found by `cpu::tests`. Our shader and CPU reference now use 128/255. Possible pippin PR (`docs/upstream/`).
- **Turnip crash on teardown.** Destroying the last `VkInstance` lets the Vulkan loader unload the driver. With
  Turnip, a thread that used Vulkan then crashes when it exits (SIGSEGV in `__nptl_deallocate_tsd`). lavapipe does
  not crash. `Headless` does not destroy its instance. The app (`screenpane-xr`) never destroys its instance.
