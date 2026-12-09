#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Builds the FFmpeg that goes into the app: static, only the HEVC decoder, LGPL options (ADR 0013).
# Run it on Linux, in the machine that runs cargo. It does nothing when the build is already there (it looks for libavcodec.pc).
# The folder (target/ffmpeg-<version>-<build number>) comes from .cargo/config.toml.
# To move to a new FFmpeg: check the signature of the tarball (ffmpeg.org/ffmpeg-devel.asc, key
# FCF986EA15E6E293A5644F10B4322F04D67658D8), then change the path in .cargo/config.toml and SHA256 here.
set -eu
SHA256=8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac
ROOT=$(cd "$(dirname "$0")/.." && pwd)
NAME=$(sed -n 's|^PKG_CONFIG_PATH.*"target/\(ffmpeg-[^/]*\)/lib/pkgconfig".*|\1|p' "$ROOT/.cargo/config.toml")
[ -n "$NAME" ] || { echo "ffmpeg.sh: no FFmpeg path in .cargo/config.toml" >&2; exit 1; }
VERSION=${NAME#ffmpeg-}; VERSION=${VERSION%-*}
PREFIX=$ROOT/target/$NAME
# Test for a file inside, not the folder: a folder that is empty or half-filled (a bad cache) must be built again.
[ ! -e "$PREFIX/lib/pkgconfig/libavcodec.pc" ] || exit 0

echo "building FFmpeg $VERSION (one time)"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"
curl -fsSL --retry 3 -o ffmpeg.tar.xz "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
echo "$SHA256  ffmpeg.tar.xz" | sha256sum -c --quiet -
tar xf ffmpeg.tar.xz
cd "ffmpeg-$VERSION"
# x86 only: without nasm, build without the assembler code (slow, but good enough for tests).
asm=; case $(uname -m) in x86_64) command -v nasm >/dev/null || asm=--disable-x86asm ;; esac
./configure --prefix="$PREFIX" --enable-static --disable-shared --enable-pic --disable-debug \
  --disable-everything --disable-autodetect --disable-programs --disable-doc --disable-network \
  --disable-avformat --disable-avfilter --disable-avdevice --disable-swscale --disable-swresample \
  --enable-decoder=hevc $asm > configure.log || { tail -20 configure.log ffbuild/config.log >&2; exit 1; }
make -j"$(nproc)" > make.log 2>&1 || { tail -30 make.log >&2; exit 1; }
# Into a side folder first, so that a stopped build leaves no half-filled folder.
make install DESTDIR="$WORK/out" > /dev/null
cp COPYING.LGPLv2.1 "$WORK/out$PREFIX/"
mkdir -p "$ROOT/target"
rm -rf "$PREFIX.new" "$PREFIX"
cp -R "$WORK/out$PREFIX" "$PREFIX.new"
mv "$PREFIX.new" "$PREFIX"
echo "FFmpeg $VERSION is in $PREFIX"
