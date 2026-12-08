// SPDX-License-Identifier: AGPL-3.0-or-later
//! Raw bindings to OpenVR's C API (made by bindgen in `build.rs`). Use `runtime` instead.
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all, unnecessary_transmutes)]

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

// The entry points are under `#if 0` in `openvr_capi.h`, so they are declared here. They are defined with C
// linkage in `openvr_api_public.cpp`. VR_InitInternal2 is declared in `openvr.h` only (C++).
unsafe extern "C" {
    pub fn VR_ShutdownInternal();
    pub fn VR_GetGenericInterface(version: *const std::os::raw::c_char, error: *mut EVRInitError) -> isize;
    pub fn VR_GetVRInitErrorAsEnglishDescription(error: EVRInitError) -> *const std::os::raw::c_char;
    pub fn VR_InitInternal2(error: *mut EVRInitError, app_type: EVRApplicationType,
        startup_info: *const std::os::raw::c_char) -> u32;
}
