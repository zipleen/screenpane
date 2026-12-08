#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the package that people install on the Frame (ADR 0013): dist/ScreenPane-<version>-steam-frame.tar.gz and
# the same as .zip. Run it on arm64 Linux with a glibc that is not newer than the Frame's (Debian trixie:
# the GitHub workflow, or tools/container.sh package).
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -sm)" = "Linux aarch64" ] || { echo "package.sh: needs arm64 Linux" >&2; exit 1; }
tools/ffmpeg.sh
cargo build --release --locked -p screenpane ${JOBS:+-j "$JOBS"}
BIN=${CARGO_TARGET_DIR:-target}/release/screenpane
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' apps/screenpane/Cargo.toml | head -1)

# Everything the app links must be on every SteamOS: no FFmpeg from the system, no new glibc.
libs=$(readelf -d "$BIN" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
for lib in $libs; do
  case $lib in
    libc.so.6|libm.so.6|libgcc_s.so.1|libstdc++.so.6|ld-linux-aarch64.so.1|libasound.so.2|libxkbcommon.so.0) ;;
    *) echo "package.sh: $BIN needs $lib, which is not on the list" >&2; exit 1 ;;
  esac
done
glibc=$(readelf -V "$BIN" | grep -o 'GLIBC_2\.[0-9]*' | sort -uV | tail -1)
[ "${glibc#GLIBC_2.}" -le 41 ] || { echo "package.sh: needs $glibc; build on Debian trixie" >&2; exit 1; }

OUT=dist/ScreenPane
rm -rf dist
mkdir -p "$OUT/bin" "$OUT/licenses" "$OUT/assets/steam"
strip -o "$OUT/bin/screenpane" "$BIN"
cp tools/ScreenPane tools/package/launch.sh tools/package/README.txt "$OUT/"
cp assets/icon.png "$OUT/"
cp assets/steam/*.png "$OUT/assets/steam/"
chmod 755 "$OUT/ScreenPane" "$OUT/launch.sh" "$OUT/bin/screenpane"

# Licenses: ours, FFmpeg, OpenVR, and each Rust crate in the app.
cp LICENSE "$OUT/licenses/ScreenPane-AGPL-3.0.txt"
cp "$(ls -d target/ffmpeg-*/ | sort -V | tail -1)COPYING.LGPLv2.1" "$OUT/licenses/FFmpeg-LGPL-2.1.txt"
cp crates/screenpane-openvr/openvr/LICENSE "$OUT/licenses/OpenVR.txt"
python3 -I tools/package/crate-licenses.py > "$OUT/licenses/Rust-crates.txt"

name=ScreenPane-$VERSION-steam-frame
tar -C dist --owner=0 --group=0 -czf "dist/$name.tar.gz" ScreenPane
(cd dist && python3 -I -m zipfile -c "$name.zip" ScreenPane && sha256sum "$name.tar.gz" "$name.zip" > SHA256SUMS)
echo "needs $glibc; made:"
ls -l dist
