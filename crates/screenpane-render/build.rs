// SPDX-License-Identifier: AGPL-3.0-or-later
//! Compiles the GLSL compute shader to SPIR-V with `glslc` (in the build container: Debian package `glslc`).
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // One shader today; add more names here.
    #[allow(clippy::single_element_loop)]
    for name in ["yuv444_to_rgb.comp"] {
        let src = format!("shaders/{name}");
        println!("cargo:rerun-if-changed={src}");
        let status = Command::new("glslc")
            .args(["-O", "--target-env=vulkan1.1", &src, "-o"])
            .arg(out.join(format!("{name}.spv")))
            .status()
            .expect("running glslc (install the `glslc` package)");
        assert!(status.success(), "glslc failed for {src}");
    }
}
