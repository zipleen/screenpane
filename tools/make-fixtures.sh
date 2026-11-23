#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Makes the committed test streams in fixtures/tiles-1080p/: 4 tiles of 1920x272 (canvas 1920x1080, like Apple's
# 1080p canvas), HEVC 4:4:4 8-bit, BT.709 full range, WPP on, no B-frames, 8 frames. Synthetic only (no screen
# content). Each tile is one colour with a white 64x64 square that moves 120 px per frame and a fixed black
# 32x32 square at (1800, 40). Measured with ffmpeg 7.1: overlay's `n` starts at 1 here, so in frame k (from 0)
# the white square starts at x = 220 + 120 k, y = 100. The tests (crates/screenpane-render/tests/pipeline.rs) know this pattern: change both together.
# Needs ffmpeg with libx265 (the build container has it). Run: tools/make-fixtures.sh
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT="$ROOT/fixtures/tiles-1080p"
mkdir -p "$OUT"
i=0
for colour in 0xC82828 0x28A03C 0x2846C8 0xDCC83C; do
  ffmpeg -hide_banner -loglevel error -y \
    -f lavfi -i "color=c=$colour:s=1920x272:r=60,format=gbrp" \
    -f lavfi -i "color=c=white:s=64x64:r=60,format=gbrp" \
    -f lavfi -i "color=c=black:s=32x32:r=60,format=gbrp" \
    -filter_complex "[0][1]overlay=x='100+120*n':y=100:format=gbrp[a];[a][2]overlay=x=1800:y=40:format=gbrp,\
scale=out_color_matrix=bt709:out_range=full,format=yuv444p" \
    -frames:v 8 -c:v libx265 -x265-params "wpp=1:keyint=8:bframes=0:repeat-headers=1:crf=2:log-level=error" \
    -color_range pc -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
    -f hevc "$OUT/band$i.hevc"
  i=$((i + 1))
done
ls -l "$OUT"
