#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Sync the workspace to the Frame and build it there (pippin's core is Linux-only, so the Mac cannot build it).
#   tools/frame.sh build            sync + cargo build --release
#   tools/frame.sh run [args...]    sync + build + run screenpane on the Frame (interactive: password prompt)
# FRAME (default steamos@frame.local) and FRAME_DIR (default screenpane) select the target.
# Uses tar over ssh: macOS openrsync misreads remote paths (docs/spikes/decoder-spike.md).
# Excludes with ^ match only at the top: bsdtar matches a plain pattern at any depth, which
# would also drop crates/*/tests.
set -eu
FRAME=${FRAME:-steamos@frame.local}
DIR=${FRAME_DIR:-screenpane}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cmd=${1:-build}; [ $# -gt 0 ] && shift

ssh "$FRAME" "mkdir -p ~/$DIR"
(cd "$ROOT" && COPYFILE_DISABLE=1 tar cf - --exclude .git --exclude '^./target' --exclude '^./tests' --exclude '^./dist' --exclude .DS_Store .) |
  ssh "$FRAME" "cd ~/$DIR && tar xf -"
ssh "$FRAME" "cd ~/$DIR && tools/ffmpeg.sh && set -o pipefail && ~/.cargo/bin/cargo build --release 2>&1 | tail -20"
case $cmd in
  build) ;;
  run) ssh -t "$FRAME" "cd ~/$DIR && taskset -c 2-7 target/release/screenpane $*" ;;
  *) echo "unknown command $cmd" >&2; exit 2 ;;
esac
