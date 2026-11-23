# M1: first XR picture

Status (2026-11-23): the whole pipeline runs on the Frame, tested unattended with test clips (no Mac, nobody
wearing the headset). Not yet seen in the headset and not yet run with the live Mac stream (needs the user's
password). Raw logs and snapshot: `tests/results/2026-11-23-m1/` (local).

## What runs
`screenpane xr` (apps/screenpane/src/xr.rs):
1. `screenpane-xr`: OpenXR instance with the OpenXR loader built in (`openxr` crate, feature `static`), Vulkan
   instance and device made by the runtime (`XR_KHR_vulkan_enable2`), session, LOCAL space, one quad layer
   (3840x2160 `R8G8B8A8_SRGB` swapchain, 1.8 m wide, 1.5 m in front by default).
2. `screenpane-decode`: one decoder thread per tile, each pinned to one fast core (cpu 2, 3, 4, 7), 1 libavcodec
   thread each; pictures go to a `TileStore` (newest per tile). Live mode uses pippin's session instead.
3. `screenpane-render`: changed tiles are copied into a mapped staging buffer, then into three R8 plane images; a
   compute shader converts YCbCr 4:4:4 to RGBA8 (BT.709, full range, same matrix as pippin); the result is copied
   bit for bit into the sRGB swapchain image (ends in `COLOR_ATTACHMENT_OPTIMAL`).
4. A new swapchain image is drawn only when new pictures came; otherwise the quad shows the last released image.

## Results (clip test, 2026-11-23)
Command: `screenpane xr --clip-dir clips --seconds 20 --always-draw --snapshot snap.ppm` (run over ssh).
Clips: the stage 1 synthetic 2160p 4:4:4 band clips (4 x 3840x540, no WPP), converted to Annex B.

- OpenXR from an ssh login works: runtime "SteamVR/OpenXR 2.18.2", max swapchain 8192x8192, 16 layers,
  Vulkan device Turnip Adreno 750. Session: IDLE -> READY -> SYNCHRONIZED; clean exit (STOPPING -> EXITING).
- Without the headset worn, the session stays SYNCHRONIZED and `should_render` is false (the runtime shows
  nothing). `--always-draw` draws anyway to test the GPU path (reason for the state: unverified, very likely the
  proximity sensor).
- XR frame loop: 72-73 frames/s.
- Decode, 4 tiles in parallel at 60 pictures/s each: p50 7-9 ms, p95 9-19 ms, max about 26 ms per tile
  (with drawing on: p50 9-12 ms, a little slower - unverified cause: memory or GPU contention).
- Draw (wait for the previous GPU job + copy 4 tiles to staging + submit), main thread: p50 1.5-1.9 ms,
  p95 2.6-3.8 ms. About 70 draws/s at 3840x2160.
- Snapshot (GPU read-back of the converted image): correct colours (black, blue and red text on light grey),
  correct tile order and size. Clip mode shows small offsets at band edges: each band plays on its own clock
  while the page scrolls. Live mode publishes all tiles of one host frame together (pippin `sync_tiles`).

## Still to do in M1
- Look at it in the headset: size, distance, sharpness, colour (needs the user).
- Live run with the Mac at 4K (needs the user's password).
- Glass-to-glass latency (needs a camera or a test pattern with a clock).
- GPU time with timestamps (now only CPU-side time).
