# OpenVR SDK (client part)

Source: https://github.com/ValveSoftware/openvr, SDK 2.15.6, commit 0924064 (IVROverlay_028, IVRInput_011; `src/runtime.rs` must ask for these same versions). Licence: BSD-3-Clause (`LICENSE`).

Copied without change: `headers/openvr.h`, `headers/openvr_capi.h`, and the files that `src/CMakeLists.txt` lists
(`src/openvr_api_public.cpp`, `src/jsoncpp.cpp`, `src/json/`, `src/ivrclientcore.h`, `src/vrcore/`).
`build.rs` builds them as a static library. Do not edit these files.
