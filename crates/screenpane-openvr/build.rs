// SPDX-License-Identifier: AGPL-3.0-or-later
// Builds Valve's OpenVR client library (static) and makes Rust bindings for its C API (the function tables).
use std::path::PathBuf;

fn main() {
    let sdk = PathBuf::from("openvr");
    let src = sdk.join("src");
    let files = [
        "openvr_api_public.cpp",
        "jsoncpp.cpp",
        "vrcore/dirtools_public.cpp",
        "vrcore/envvartools_public.cpp",
        "vrcore/pathtools_public.cpp",
        "vrcore/sharedlibtools_public.cpp",
        "vrcore/hmderrors_public.cpp",
        "vrcore/vrpathregistry_public.cpp",
        "vrcore/strtools_public.cpp",
    ];
    let mut cc = cc::Build::new();
    cc.cpp(true)
        .std("c++14")
        .include(&src)
        .include(sdk.join("headers"))
        .include(src.join("vrcore"))
        .define("VRCORE_NO_PLATFORM", None)
        .define("VR_API_PUBLIC", None)
        .define("LINUX", None)
        .define("POSIX", None)
        .warnings(false);
    // The same defines as the SDK's CMakeLists.txt on Linux.
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        cc.define("LINUXARM64", None);
    } else {
        cc.define("LINUX64", None);
    }
    // Valve's source is built as it is (no edits). Linux also needs dlopen from libdl.
    for f in files {
        cc.file(src.join(f));
        println!("cargo:rerun-if-changed={}", src.join(f).display());
    }
    cc.compile("openvr_api");
    println!("cargo:rustc-link-lib=dl");

    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=openvr/headers/openvr_capi.h");
    let bindings = bindgen::Builder::default()
        .header("wrapper.h")
        .clang_arg("-I.")
        .prepend_enum_name(false)
        .allowlist_type("VR_IVR(System|Compositor|Overlay|Input|Applications)_FnTable")
        .allowlist_type("EVR.*|ETracking.*|ETexture.*|ETracked.*|EColorSpace|Hmd.*|VRTextureBounds_t|Texture_t")
        .allowlist_type("Input.*ActionData_t|VRActiveActionSet_t|VRActionHandle_t|VRActionSetHandle_t|VRInputValueHandle_t")
        .allowlist_type("EGamepadTextInput.*|EKeyboardFlags|VREvent_t|VROverlayFlags|EDeviceActivityLevel|VROverlayError")
        .allowlist_type("VRVulkanTextureData_t|VROverlayHandle_t|TrackedDevicePose_t|TrackedDeviceIndex_t")
        .allowlist_var("k_nActionSetOverlayGlobalPriorityMin|k_unMaxTrackedDeviceCount|EGamepadTextInput.*|EKeyboardFlags_.*|E(VR|Tracking|Texture|Tracked|ColorSpace).*|VROverlayFlags_.*|EDeviceActivityLevel_.*")
        .layout_tests(false)
        .generate()
        .expect("bindgen failed on openvr_capi.h");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    bindings.write_to_file(out.join("bindings.rs")).expect("writing bindings");
}
