// SPDX-License-Identifier: AGPL-3.0-or-later
//! Replaces pippin's `clipboard` module. pippin mirrors the Mac pasteboard into the desktop clipboard; the
//! Frame XR app has no desktop clipboard yet, so this drains what the Mac sends and does nothing else.
//! The signature must match the call in `session/mod.rs` (`crate::clipboard::run`).

use std::sync::Arc;

use crossbeam_channel::Receiver;

use crate::proto::clipboard::Content;
use crate::session::{Control, Shared};

pub(crate) fn run(_shared: Arc<Shared>, _control: Arc<Control>, remote: Receiver<Content>) {
    for _ in remote.iter() {}
}
