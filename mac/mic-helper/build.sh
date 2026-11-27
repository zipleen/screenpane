#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds Remote Mic: the driver, the menu bar app, and the test tools. Needs the Xcode command line tools.
#   ./build.sh          build everything
#   ./build.sh test     build, then run the tests that need no installed driver
# Output: $REMOTE_MIC_BUILD (default ~/Library/Caches/remote-mic-build; never inside a shared folder, where the
# linker and codesign can fail). SIGN_IDENTITY names a code signing identity; default: the first "Apple
# Development" one, else ad-hoc ("-"). RELEASE=1 (used by notarize.sh) signs with the hardened runtime and a
# secure timestamp.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${REMOTE_MIC_BUILD:-$HOME/Library/Caches/remote-mic-build}
if [ -z "${SIGN_IDENTITY:-}" ]; then
  SIGN_IDENTITY=$(security find-identity -v -p codesigning 2>/dev/null |
    sed -n 's/.*"\(Apple Development: [^"]*\)".*/\1/p' | head -1)
  SIGN_IDENTITY=${SIGN_IDENTITY:--}
fi
mkdir -p "$OUT/obj"
# Compile from a copy: on a shared folder the Swift compiler can find a source "modified during the build".
rm -rf "$OUT/src"
mkdir -p "$OUT/src"
cp -R "$HERE/driver" "$HERE/helper" "$HERE/tests" "$HERE/PROTOCOL.md" "$OUT/src/"
SRC="$OUT/src"

echo "== driver"
DRIVER="$OUT/RemoteMic.driver"
rm -rf "$DRIVER"
mkdir -p "$DRIVER/Contents/MacOS"
cp "$SRC/driver/Info.plist" "$DRIVER/Contents/Info.plist"
clang -std=c17 -Wall -Wextra -Werror -O2 -arch arm64 -arch x86_64 -mmacosx-version-min=14.0 -bundle \
  -fvisibility=hidden -framework CoreFoundation "$SRC/driver/RemoteMicDriver.c" \
  -o "$DRIVER/Contents/MacOS/RemoteMic"
clang -std=c17 -Wall -Wextra -Werror -framework CoreFoundation "$SRC/driver/driver_test.c" -o "$OUT/driver_test"

# The app's sources without its user interface; the test tool uses them too.
H="$SRC/helper"
swift_build() {
  swiftc -O -warnings-as-errors -swift-version 5 "$@" \
    "$H/Proto.swift" "$H/JitterBuffer.swift" "$H/Store.swift" "$H/AudioFeed.swift" "$H/TapMic.swift" "$H/Server.swift"
}

echo "== app"
APP="$OUT/Remote Mic.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS"
cp "$H/Info.plist" "$APP/Contents/Info.plist"
for arch in arm64 x86_64; do
  swift_build -parse-as-library -target "$arch-apple-macos14.2" -module-name RemoteMic "$H/App.swift" \
    -o "$OUT/obj/remote-mic-$arch"
done
lipo -create "$OUT/obj/remote-mic-arm64" "$OUT/obj/remote-mic-x86_64" -output "$APP/Contents/MacOS/remote-mic"

echo "== test tools"
swift_build -module-name RemoteMicTest "$SRC/tests/main.swift" -o "$OUT/remote-mic-test"
swiftc -O -warnings-as-errors -swift-version 5 "$SRC/tests/record-mic.swift" -o "$OUT/record-mic"

echo "== sign with: $SIGN_IDENTITY"
if [ "${RELEASE:-0}" = 1 ]; then
  codesign --force --sign "$SIGN_IDENTITY" --timestamp --options runtime "$DRIVER"
  codesign --force --sign "$SIGN_IDENTITY" --timestamp --options runtime \
    --entitlements "$H/RemoteMic.entitlements" "$APP"
else
  codesign --force --sign "$SIGN_IDENTITY" --timestamp=none "$DRIVER"
  codesign --force --sign "$SIGN_IDENTITY" --timestamp=none "$APP"
fi

if [ "${1:-}" = test ]; then
  echo "== tests"
  "$OUT/driver_test" "$DRIVER/Contents/MacOS/RemoteMic"
  "$OUT/remote-mic-test" check
fi
echo "built in $OUT"
