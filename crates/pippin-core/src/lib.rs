// SPDX-License-Identifier: AGPL-3.0-or-later
//! pippin-core: pippin's core modules, compiled unchanged from `vendor/pippin` (ADR 0002).
//!
//! pippin (https://github.com/jonesy827/pippin, AGPL-3.0-or-later, copyright pippin contributors) is a binary
//! crate. This shim compiles its protocol, RTP, video, audio and session modules as a library, so ScreenPane
//! can use them without a fork. Do not edit files under `vendor/pippin`; changes go upstream as pull requests.
//!
//! Only `clipboard` is ours: pippin's version mirrors the desktop clipboard (arboard, Wayland), which a
//! Frame XR app does not have. Ours shares one clipboard between all Macs of the app (ADR 0011). See
//! `clipboard.rs`.

#[path = "../../../vendor/pippin/src/audio/mod.rs"]
#[allow(dead_code, unused_imports)]
pub mod audio;
#[path = "../../../vendor/pippin/src/errors.rs"]
#[allow(dead_code, unused_imports)]
pub mod errors;
#[path = "../../../vendor/pippin/src/proto/mod.rs"]
#[allow(dead_code, unused_imports)]
pub mod proto;
#[path = "../../../vendor/pippin/src/rtp/mod.rs"]
#[allow(dead_code, unused_imports)]
pub mod rtp;
#[path = "../../../vendor/pippin/src/session/mod.rs"]
#[allow(dead_code, unused_imports)]
pub mod session;
/// pippin's reconnect policy (pure logic from its desktop UI): back-off between attempts, give up after 10
/// minutes without video.
#[path = "../../../vendor/pippin/src/ui/reconnect.rs"]
#[allow(dead_code)]
pub mod reconnect;
#[path = "../../../vendor/pippin/src/video/mod.rs"]
#[allow(dead_code, unused_imports)]
pub mod video;

pub mod clipboard;
