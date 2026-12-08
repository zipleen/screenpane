#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Core test suite on the Frame, with nobody wearing the headset: syncs the tree, builds, and runs every test
# with the real decoder, the real GPU (SCREENPANE_REQUIRE_GPU=1) and the XR end-to-end test
# (SCREENPANE_XR_TEST=1, apps/screenpane/tests/core_xr.rs). SteamVR must be running on the Frame.
# Run it before every commit that touches the picture, input or XR code. Exit code 0: nothing core is broken.
#   tools/frame-test.sh [extra cargo test args]
# FRAME (default steamos@frame.local) and FRAME_DIR (default screenpane) select the target.
set -eu
FRAME=${FRAME:-steamos@frame.local}
DIR=${FRAME_DIR:-screenpane}
ROOT=$(cd "$(dirname "$0")/.." && pwd)

ssh "$FRAME" "pgrep -x vrserver >/dev/null" || { echo "SteamVR (vrserver) is not running on $FRAME" >&2; exit 1; }
ssh "$FRAME" "mkdir -p ~/$DIR"
# Excludes with ^ match only at the top (bsdtar matches a plain pattern at any depth).
(cd "$ROOT" && COPYFILE_DISABLE=1 tar cf - --exclude .git --exclude '^./target' --exclude '^./tests' --exclude '^./dist' \
  --exclude .DS_Store .) 2>/dev/null | ssh "$FRAME" "cd ~/$DIR && tar xf - 2>/dev/null"
# --test-threads=1: the GPU and XR tests must not run at the same time (one XR session at a time).
if ssh "$FRAME" "cd ~/$DIR && tools/ffmpeg.sh && SCREENPANE_REQUIRE_GPU=1 SCREENPANE_XR_TEST=1 taskset -c 2-7 \
    ~/.cargo/bin/cargo test --release --workspace $* -- --test-threads=1 2>&1"; then
  echo "frame-test: all tests passed"
else
  echo "frame-test: FAILED" >&2
  exit 1
fi
