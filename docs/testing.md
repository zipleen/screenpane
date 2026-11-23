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

## Build and run on the Frame
`tools/frame.sh` copies the workspace with tar over ssh (not rsync: macOS openrsync misreads remote paths), then builds.

```sh
tools/frame.sh build
tools/frame.sh run <mac-host> -u <user> --seconds 60 --stats-json stats.jsonl
```

`run` pins the app to the fast cores (`taskset -c 2-7`) and asks for the password on the terminal.
The Frame goes to sleep: wake it if ssh times out.

## Tests
- `cargo test` (on the Frame) runs pippin's unit tests only if we add them to the shim; not done yet.
- Test tools and raw results stay in `tests/` (local, not in git). Findings go to `docs/`.
