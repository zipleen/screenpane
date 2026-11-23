# 0002 Module layout: a Rust workspace that uses pippin unchanged

Status: proposed (2026-11-23). Follows ADR 0003 (build on pippin, in Rust). Waits for the user's OK.
User preference (2026-11-23): "it would be better if we could use it as is". A GitHub fork only when we send a PR.

## Context
- pippin is one binary crate, 12.8k lines (commit 5f3cc89, 2026-11-22). Its modules and what they use:

  | Module | Lines | Uses | Desktop-only? |
  |---|---|---|---|
  | `proto` (handshake, SRP auth, offers, messages, clipboard msgs) | 2.1k | `errors` | no |
  | `rtp` (SRTP, RTCP, HEVC depacketizer, assembler, stats) | 2.3k | `proto` | no |
  | `video` (libavcodec via bindgen) | 0.7k | - | no |
  | `audio` (AAC via libfdk-aac, cpal) | 0.5k | - | no |
  | `session` (control, media, metrics, operating point) | 3.4k | proto, rtp, video, audio, errors, clipboard | no (one use of `clipboard`) |
  | `ui` (winit, wgpu, egui, keymap, reconnect) | 2.4k | session, video, proto | **yes** |
  | `clipboard`, `credentials`, `main` | 1.0k | session, proto / keyring | **yes** |

- So about 9.3k lines are a clean library ("core") and 2.8k lines are the desktop app.
- On the Frame: OpenXR runtime is SteamVR (`~/.config/openxr/1/active_runtime.json`, `linuxarm64/vrclient.so`;
  `vrserver` and `vrcompositor` run), `libopenxr_loader` is installed, Flatpak 1.15.8 exists (checked 2026-11-23).

## Decision
Repository layout:

```
screenpane/
  Cargo.toml                 workspace
  vendor/pippin/             git submodule: upstream pippin, unchanged, pinned to a commit
  crates/
    pippin-core/             shim: compiles pippin's core files with #[path], uses pippin's build.rs
    screenpane-decode/       tile decoders on the fast cores (cpu2-7), frame pool, timing
    screenpane-render/       Vulkan (ash): upload Y/Cb/Cr planes, YCbCr->RGB, one texture per display
    screenpane-xr/           OpenXR session on SteamVR (openxr crate), quad/cylinder layers, head pose, recentre
    screenpane-input/        controller ray -> pointer, triggers -> buttons, scroll, keyboard
  apps/
    screenpane/              the binary: connect dialog, wires core + decode + render + xr + input
  packaging/flatpak/         install route (unverified that a Flatpak can reach SteamVR on the Frame)
  tests/                     local test tools and raw results, not in git (findings are in docs/)
  docs/
```

Rules:
- `vendor/pippin` is upstream pippin, **unchanged**, pinned to one commit. No fork is needed to use it.
- `crates/pippin-core` is our shim crate. Its `lib.rs` has `#[path = "../../vendor/pippin/src/proto/mod.rs"] pub mod proto;`
  (same for `rtp`, `video`, `audio`, `session`, `errors`, `clipboard`) and its `Cargo.toml` has
  `build = "../../vendor/pippin/build.rs"` for the FFmpeg bindings. Checked on commit 5f3cc89: these modules use only
  each other (`crate::audio|clipboard|errors|proto|rtp|session|video`), never `ui`, `credentials` or `main`.
  Entry point: `session::Session::start(cfg, display, sink)`; pictures come through `FrameStore`.
- Items marked `pub(crate)` in pippin are visible inside the shim only. Adapters that need them live in the shim.
- To update pippin: move the submodule to a new commit and fix the shim. Pin; never follow `main` blindly.
- A GitHub fork is needed only to send a pull request. The user makes it then (no PR is planned yet).
- Our crates depend on `pippin-core` only, never on its `ui`. Everything in `crates/` and `apps/` is our code. Name: ScreenPane (repo `screenpane`).
- We do not patch pippin in this repo. A change that pippin needs goes upstream as a PR; Frame-only code lives in `crates/`.
- No desktop window: pippin's `ui` is never built. Thread affinity and the stream dump live in `screenpane-decode`.
  If they turn out useful to pippin too, offer them upstream later.
- Swift: no Swift code is planned. The `#if canImport` rule in AGENTS.md applies only if Swift comes back.

XR and UI stack (user, 2026-11-23):
- All Rust: `openxr` + `ash` for the XR session, swapchains and rendering; `egui` for menus is an option (unverified
  that it fits an OpenXR quad layer well).
- Fallback: if M1 (first XR picture) gets stuck on low-level OpenXR or Vulkan work, use StereoKit, through its
  Rust bindings (stereokit-rust) or with a small C++ front end over our Rust core.

## Consequences
- Builds need: Rust >= 1.95, clang/libclang (bindgen), FFmpeg headers, ALSA, libfdk-aac (optional), Vulkan and
  OpenXR headers. All present on the Frame except the Vulkan/OpenXR dev headers (unverified).
- Build on the Frame over ssh first (pippin: 1m47s). Cross-compiling from the Mac needs an aarch64 sysroot with
  FFmpeg: later.
- The shim depends on pippin's internal file layout. An upstream refactor can break it; the pin protects us until we
  update. If upstream later adds a library target, drop the shim and depend on it directly (could be our PR).
- `wgpu` (used by pippin's UI) is not used by our app; we use `ash` directly, because OpenXR needs the Vulkan
  instance and device that the runtime asks for (wgpu cannot share them easily - unverified for wgpu 30).
