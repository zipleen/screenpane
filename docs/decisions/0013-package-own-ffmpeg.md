# 0013 A package to download, with our own FFmpeg in the app

Status: accepted 2026-12-08 (user: "let's bundle ffmpeg then inside. this needs to work past new steamOS", and
"can you make it that this can build with github runners and create the package").

## Context
- The app used SteamOS's FFmpeg. A SteamOS update changed FFmpeg 7 to 8: the old program then had the wrong library
  version, and an old build read FFmpeg's structs at wrong offsets (ADR 0012).
- Other people could only install ScreenPane by building it on the Frame.
- The Mac sends HEVC 4:4:4, which the Frame's video chip does not decode. So decoding is on the CPU, and SteamOS's
  FFmpeg gives us nothing that our own copy does not have.

## Decision
- **FFmpeg is inside the app.** `tools/ffmpeg.sh` builds FFmpeg 8.1.4 (pinned, with its SHA-256; the signature was
  checked by hand with FFmpeg's release key) as static libraries with only the HEVC decoder, in
  `target/ffmpeg-<version>-<build number>`. `.cargo/config.toml` tells pippin's build script to use it, so pippin does
  not change.
- **The package** (`tools/package.sh`): one folder, as `.tar.gz` and `.zip`. It has the app, the launcher, `launch.sh`,
  the icon and the licenses. Frameloader takes a zip, tar or folder with a Linux ARM64 build and starts `launch.sh`;
  Frame Control takes a zip or folder and prefers a shell script at the top
  ([Frameloader](https://github.com/travelerdev/frameloader),
  [Frame Control](https://github.com/saphid/frame-control/blob/main/docs/sideloading.md)).
- **It is built on Debian trixie** (glibc 2.41), which is older than the Frame's glibc (2.43 on SteamOS 0.5.11).
  `package.sh` stops if the app needs a newer glibc or a library that is not on its short list.
- **GitHub builds it** (`.github/workflows/package.yml`) on an arm64 runner: tests, then the package. It runs only on a tag
  `v<version>` (too heavy for every commit), and the tag makes a release.

## Consequences
- A SteamOS update can no longer break the decoder. The app still uses these SteamOS libraries: glibc, libstdc++,
  libgcc, ALSA, xkbcommon, Vulkan, and SteamVR's `vrclient`. Their interfaces are stable.
- Sound needs SteamOS's `libfdk-aac.so.2` (pippin loads it at run time). Without it the app works with no sound. We do
  not put it in the package: its license does not go together with the AGPL.
- We must update FFmpeg ourselves when its HEVC decoder gets a security fix.
- FFmpeg is LGPL 2.1 or later. Our source is open and has the build script, so anybody can link another FFmpeg.
- When other people get the package, they must be able to get the source (AGPL). So the repository must be public
  before a release is.
- HEVC has patents. FFmpeg gives no patent license. Not studied.

## Checked on the Frame (2026-12-08)
Decode times of the 4K test clips (4 tiles, 60 fps), SteamOS's FFmpeg 8.0.1 against ours, 15 s each, with 25 s of rest
between the runs. The Frame has a slow and a fast state that does not depend on the app, so compare in the same state:

| State | SteamOS's FFmpeg, p50 / p95 | Ours, p50 / p95 |
|---|---|---|
| Slow | 20.6 / 35.0 ms | 20.5 / 35.4 and 20.7 / 36.3 ms |
| Fast | 8.7 / 13.1 and 8.7 / 12.7 ms | 8.2 / 12.3 ms |

No difference. The app is 1.8 MB larger.
