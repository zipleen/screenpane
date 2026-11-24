#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Installs ScreenPane on the Frame: syncs and builds it there (tools/frame.sh build), installs the launcher script
# (tools/ScreenPane -> ~/screenpane/ScreenPane), and adds it to the Steam library once (steamos-add-to-steam; Steam
# must be running). Then start "ScreenPane" from the library in the headset.
# FRAME (default steamos@frame.local) and FRAME_DIR (default screenpane) select the target.
set -eu
FRAME=${FRAME:-steamos@frame.local}
DIR=${FRAME_DIR:-screenpane}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
"$ROOT/tools/frame.sh" build
ssh "$FRAME" "cp ~/$DIR/tools/ScreenPane ~/$DIR/ScreenPane && chmod +x ~/$DIR/ScreenPane"
# Already in the library? Steam keeps non-Steam shortcuts in shortcuts.vdf (binary; the path is plain text in it).
if ssh "$FRAME" "grep -aqs '$DIR/ScreenPane' ~/.steam/steam/userdata/*/config/shortcuts.vdf"; then
  echo "ScreenPane is already in the Steam library"
else
  ssh "$FRAME" "steamos-add-to-steam ~/$DIR/ScreenPane"
  echo "added ScreenPane to the Steam library"
fi
