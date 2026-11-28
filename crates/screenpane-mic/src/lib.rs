// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-mic: the Frame's microphone on the Mac. This is the client of the Remote Mic helper
//! (<https://github.com/zipleen/network-microphone>, ADR 0010). The protocol is in `../PROTOCOL.md`, a copy of the
//! helper's file: its test vectors are this crate's tests. It has nothing to do with Apple's Screen Sharing protocol
//! and does not use pippin.
//!
//! * [`request_pairing`] then [`PendingPair::confirm`]: once per Mac. The user clicks Allow on the Mac and types
//!   the code it shows; this gives a [`DeviceKey`] to keep.
//! * [`MicSender`]: captures the microphone and sends it, until dropped.

mod capture;
mod client;
pub mod proto;

pub use capture::{Parec, Source, Tone};
pub use client::{LinkState, MicSender, PairError, PendingPair, SourceFactory, request_pairing};
pub use proto::{DeviceKey, PORT, Status, normalize_code};
