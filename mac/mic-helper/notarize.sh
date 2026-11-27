#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds a release of Remote Mic, signs it with your Developer ID, has Apple notarize it, and staples the ticket.
# NOT TESTED YET (no Developer ID certificate on the build Mac).
#
# Once, on your Mac (you type the app-specific password; it goes to your Keychain, never into this repository):
#   xcrun notarytool store-credentials remote-mic --apple-id <your Apple ID> --team-id <your team id>
# Then:
#   SIGN_IDENTITY="Developer ID Application: <name> (<team id>)" ./notarize.sh
# NOTARY_PROFILE names another stored profile. Result: <build folder>/RemoteMic-<version>.zip
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${REMOTE_MIC_BUILD:-$HOME/Library/Caches/remote-mic-build}
PROFILE=${NOTARY_PROFILE:-remote-mic}
case ${SIGN_IDENTITY:-} in
  "Developer ID Application:"*) ;;
  *) echo "Set SIGN_IDENTITY to your \"Developer ID Application: ...\" certificate. Found:" >&2
     security find-identity -v -p codesigning >&2
     exit 2 ;;
esac
export SIGN_IDENTITY
RELEASE=1 "$HERE/build.sh" test
APP="$OUT/Remote Mic.app"
VERSION=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$APP/Contents/Info.plist")
STAGE="$OUT/notarize"
rm -rf "$STAGE"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/Remote Mic.app"
ditto "$OUT/RemoteMic.driver" "$STAGE/RemoteMic.driver"
ditto -c -k "$STAGE" "$OUT/notarize.zip"
xcrun notarytool submit "$OUT/notarize.zip" --keychain-profile "$PROFILE" --wait
# The app carries its ticket; the driver's ticket is looked up online by macOS.
xcrun stapler staple "$STAGE/Remote Mic.app"
ZIP="$OUT/RemoteMic-$VERSION.zip"
rm -f "$ZIP"
ditto -c -k "$STAGE" "$ZIP"
rm -f "$OUT/notarize.zip"
spctl --assess --type execute --verbose "$STAGE/Remote Mic.app"
echo "release: $ZIP"
