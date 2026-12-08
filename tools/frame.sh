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
(cd "$ROOT" && COPYFILE_DISABLE=1 tar cf - --exclude .git --exclude '^./target' --exclude '^./tests' --exclude .DS_Store .) |
  ssh "$FRAME" "cd ~/$DIR && tar xf -"
# A SteamOS update can bring a new FFmpeg. Cargo does not see that (the headers have old dates) and keeps the old
# bindings: the app then reads FFmpeg's structs at wrong offsets. So make pippin-core again when the version changes.
ssh "$FRAME" "bash -s" <<EOF
set -eo pipefail
cd ~/$DIR
now=\$(pkg-config --modversion libavcodec libavutil | tr '\n' ' ')
if [ "\$now" != "\$(cat target/ffmpeg-version 2>/dev/null)" ]; then
  echo "FFmpeg is now \$now: building pippin-core again"
  ~/.cargo/bin/cargo clean --release -p pippin-core
fi
~/.cargo/bin/cargo build --release 2>&1 | tail -20
echo "\$now" > target/ffmpeg-version
EOF
case $cmd in
  build) ;;
  run) ssh -t "$FRAME" "cd ~/$DIR && taskset -c 2-7 target/release/screenpane $*" ;;
  *) echo "unknown command $cmd" >&2; exit 2 ;;
esac
