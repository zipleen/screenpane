#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copy this working tree into the build container and run cargo there (pippin's core is Linux-only).
# The tree goes to ~/src in the container, not to the mounted repo (~/work/screenpane), so the host checkout
# is never overwritten. Excludes with ^ match only at the top: bsdtar matches a plain pattern at any depth, which
# would also drop crates/*/tests.
#   tools/container.sh build | check | test | clippy | cargo <args...>
#   tools/container.sh package   the package for the Frame (tools/package.sh), copied back to dist/
# CONTAINER (default dev@192.168.2.55) and CONTAINER_PORT (default 2222) select the container.
set -eu
CONTAINER=${CONTAINER:-dev@192.168.2.55}
PORT=${CONTAINER_PORT:-2222}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cmd=${1:-build}; [ $# -gt 0 ] && shift
case $cmd in
  build) args="build --release -j 3" ;;
  check) args="check --all-targets -j 3" ;;
  test) args="test -j 3" ;;
  clippy) args="clippy --all-targets -j 3" ;;
  cargo) args="$*" ;;
  package) args= ;;
  *) echo "unknown command $cmd" >&2; exit 2 ;;
esac
(cd "$ROOT" && COPYFILE_DISABLE=1 tar cf - --exclude .git --exclude '^./target' --exclude '^./tests' --exclude '^./.docker-data' --exclude '^./dist' \
  --exclude .DS_Store .) | ssh -p "$PORT" "$CONTAINER" 'mkdir -p ~/src && cd ~/src && tar xf -'
if [ "$cmd" = package ]; then
  ssh -p "$PORT" "$CONTAINER" ". ~/.profile; cd ~/src && JOBS=3 tools/package.sh"
  mkdir -p "$ROOT/dist"
  exec scp -P "$PORT" "$CONTAINER:src/dist/ScreenPane-*" "$CONTAINER:src/dist/SHA256SUMS" "$ROOT/dist/"
fi
ssh -p "$PORT" "$CONTAINER" ". ~/.profile; cd ~/src && tools/ffmpeg.sh && cargo $args"
