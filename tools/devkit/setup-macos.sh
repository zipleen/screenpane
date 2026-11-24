#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Sets up Valve's SteamOS Devkit Client (MIT, https://gitlab.steamos.cloud/devkit/steamos-devkit) on macOS:
# clones it at a pinned commit, applies tools/devkit/macos.patch, installs its Python packages with uv, and starts it.
#   tools/devkit/setup-macos.sh [folder]     (default: ~/steamos-devkit)
# Needs uv (brew install uv) and Xcode's command line tools (pyimgui is built from source).
set -eu
COMMIT=f0610d2b741e599fcf36d0094d494a8ae888c98f   # upstream release v0.20261029.0
DIR=${1:-$HOME/steamos-devkit}
HERE=$(cd "$(dirname "$0")" && pwd)
command -v uv >/dev/null || { echo "uv is missing: brew install uv" >&2; exit 1; }
if [ ! -d "$DIR/.git" ]; then
  git clone https://gitlab.steamos.cloud/devkit/steamos-devkit.git "$DIR"
fi
cd "$DIR"
git fetch -q origin
git checkout -q "$COMMIT"
if git apply --check "$HERE/macos.patch" 2>/dev/null; then
  git apply "$HERE/macos.patch"
fi
uv sync --python 3.13
cd client
exec ../.venv/bin/python devkit-gui.py
