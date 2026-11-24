# Build and test

## Where things build
- **Mac (VM, shared folder):** edit code here. `cargo build` stops in `pippin-core`: pippin's session code calls
  `set_tcp_user_timeout`, which `socket2` has on Linux only (`vendor/pippin/src/session/mod.rs`). Everything else
  compiled on 2026-11-23 (FFmpeg 8 bindings included). A `cfg(target_os = "linux")` guard is a good upstream PR.
- **Frame:** builds and runs everything. Rust is in `~/.cargo` (rustup, cargo 1.100.0); FFmpeg 7.0 headers, clang
  and ALSA are installed.

## Mac setup
- Rust: rustup, `~/.cargo/bin` (minimal profile).
- Build output must not be on `/Volumes/My Shared Files`: it cannot memory-map object files ("memory map must have a
  non-zero length"). Use a local target dir:

```sh
export CARGO_TARGET_DIR="$HOME/Library/Caches/screenpane-target"
```

## Build container (Raspberry Pi arm64 or x86-64)
`docker-compose.yml` + `docker/Dockerfile`: Debian trixie, Rust 1.100.0 (rustup), clang/libclang, FFmpeg dev
headers (7.1 in trixie - unverified exact version), ALSA, Vulkan and OpenXR headers, glslc. Same file on both
architectures (`debian:trixie` is multi-arch). Not tested yet (no Docker on the Mac VM).

1. Put your public key(s) in `SSH_AUTHORIZED_KEYS` in `docker-compose.yml`.
2. Start it from the repo folder (with `git submodule update --init` done), with your host user id:

```sh
DEV_UID=$(id -u) docker compose up -d --build
```

3. Log in (key only; no passwords, no root login):

```sh
ssh -p 2222 dev@<host>
```

- Host folders, no Docker volumes: the repo folder (`SCREENPANE_SRC`, default the compose folder) is
  `~/work/screenpane` in the container, so edits on either side are the same files. Build output, cargo caches and
  the ssh host key are in `SCREENPANE_DATA` (default `./.docker-data`, ignored by git). Build output is `~/target`
  (`CARGO_TARGET_DIR`), not inside the repo.
- `DEV_UID` must be your host user id, or files the container writes in the repo belong to another user.
- `dev` has passwordless sudo **inside the container only**, to add packages while we work.
- The SSH host key is kept in `.docker-data/ssh-host-keys`, so its fingerprint stays the same; the container log
  prints it on start (`docker compose logs build`).
- arm64 (Raspberry Pi) has the Frame's CPU architecture: release binaries may run on the Frame if its glibc is
  the same or newer (unverified). x86-64 builds are for compile checks and tests only.
- What it cannot do: SteamVR, the XR display and the Frame's Wi-Fi path. Real runs stay on the Frame.

### Build in the container from the Mac
`tools/container.sh build` copies the Mac's working tree to `~/src` in the container (not to the mounted host
checkout) and runs `cargo build --release` there. Also `check`, `test`, `clippy`, `cargo <args>`.

Checked 2026-11-23 (Raspberry Pi container, arm64): the release binary runs on the Frame as is. It needs at most
`GLIBC_2.34` (Frame: glibc 2.39) and links `libavcodec.so.61` (container FFmpeg 7.1, Frame FFmpeg 7.0, same ABI
major version). All libraries were found on the Frame (`ldd`).

## Build and run on the Frame
`tools/frame.sh` copies the workspace with tar over ssh (not rsync: macOS openrsync misreads remote paths), then builds.

```sh
tools/frame.sh build
tools/frame.sh run <mac-host> -u <user> --seconds 60 --stats-json stats.jsonl
```

`run` pins the app to the fast cores (`taskset -c 2-7`) and asks for the password on the terminal.
The Frame goes to sleep: wake it if ssh times out.

## Unattended tests on the Frame (no Mac, no password)
Clips: convert the stage 1 band clips to Annex B once (`ffmpeg -i band0.mkv -c copy -bsf:v hevc_mp4toannexb -f hevc
band0.hevc`, same for 1-3) into `~/screenpane/clips/` on the Frame. Then, over ssh (SteamVR must be running):

```sh
screenpane xr --clip-dir clips --seconds 20 --always-draw --snapshot snap.ppm
```

`--always-draw` draws even when nobody wears the headset; `--snapshot` saves the converted picture (PPM).

## Live options (2026-11-23)
- `--session share|separate`: share the console user's screen, or log in to your own session (pippin `Alt`).
- `--curtain on|off` (share only, default on) and `--curtain-note TEXT`.
- `--background passthrough|black` (default passthrough).
- `--keyboard auto|off`, `--keyboard-layout pt --keyboard-variant mac` (any xkb layout), `--mouse-speed 2`.
  Ctrl+Alt+Super+Escape gives keyboards and mice back to SteamOS. Pair a keyboard with `bluetoothctl` first.

## Tests
- `tools/container.sh test` runs all tests in the build container. The GPU test uses Mesa lavapipe there
  (`mesa-vulkan-drivers`); on the Frame it uses the real GPU.
- Pipeline regression tests: `crates/screenpane-render/tests/pipeline.rs`. They decode the committed test
  streams in `fixtures/tiles-1080p/` (made by `tools/make-fixtures.sh`, synthetic, no screen content), convert
  them on the CPU and on the GPU, and check the known pattern. With no Vulkan device the GPU test prints
  `SKIPPED` and passes; set `SCREENPANE_REQUIRE_GPU=1` to make it fail instead.
- On the Frame (real decoder and GPU): sync the tree as `tools/frame.sh` does, then in `~/screenpane` run
  `SCREENPANE_REQUIRE_GPU=1 cargo test -p screenpane-render -p screenpane-decode -p screenpane-input`.
- Real streams: record with pippin's `PIPPIN_DUMP_HEVC=tests/recordings/<name>.hevc` (needs the index patch in
  `docs/upstream/`), then `cargo test -p screenpane-render --test pipeline -- --ignored`. Recordings are
  private screen content: they stay in `tests/` (not in git).
- `cargo test` runs pippin's unit tests only if we add them to the shim; not done yet.
- Test tools and raw results stay in `tests/` (local, not in git). Findings go to `docs/`.
