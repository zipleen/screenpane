// SPDX-License-Identifier: AGPL-3.0-or-later
//! Replaces pippin's `clipboard` module. pippin mirrors the Mac pasteboard into the desktop clipboard; the
//! Frame XR app has no desktop clipboard, so here the Macs share one clipboard with each other (ADR 0011).
//! The signature of `run` must match the call in `session/mod.rs` (`crate::clipboard::run`).
//!
//! Every running session is a member of one process-wide hub. The hub keeps the current shared value. The
//! rules are in `Hub` (pure, no I/O). Parts of the code come from pippin's `clipboard.rs` (AGPL-3.0-or-later,
//! pippin contributors). Clipboard contents are never logged: only the kind and the size.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

use crossbeam_channel::{Receiver, RecvTimeoutError};
use parking_lot::Mutex;

use crate::proto::clipboard::{Content, send_png, send_text};
use crate::session::{Control, Shared};

const POLL: Duration = Duration::from_millis(500);
/// Larger texts are not shared.
const MAX_SEND: usize = 8 << 20;
/// Larger encoded images are not shared.
const MAX_SEND_IMAGE: usize = 32 << 20;

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// One clipboard value. Images are always PNG-encoded.
enum Value {
    Text(String),
    /// PNG bytes and the fingerprint of the pixels (the PNG bytes can differ after a round trip through a Mac).
    Png(Vec<u8>, u64),
}

fn hash_of(tag: u8, data: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    (tag, data).hash(&mut h);
    h.finish()
}

impl Value {
    fn text(t: &str) -> Value {
        Value::Text(normalize(t))
    }

    fn png(data: Vec<u8>) -> Value {
        // Same pixels = same value, even when the PNG bytes differ. If it does not decode, use the bytes.
        let fp = match image::load_from_memory_with_format(&data, image::ImageFormat::Png) {
            Ok(img) => {
                let rgba = img.into_rgba8();
                let (w, h) = rgba.dimensions();
                let mut hs = DefaultHasher::new();
                (2u8, w, h, rgba.as_raw()).hash(&mut hs);
                hs.finish()
            }
            Err(_) => hash_of(1, &data),
        };
        Value::Png(data, fp)
    }

    fn fingerprint(&self) -> u64 {
        match self {
            Value::Text(t) => hash_of(0, t.as_bytes()),
            Value::Png(_, fp) => *fp,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Value::Text(_) => "text",
            Value::Png(..) => "image",
        }
    }

    fn len(&self) -> usize {
        match self {
            Value::Text(t) => t.len(),
            Value::Png(p, _) => p.len(),
        }
    }

    fn wire(&self) -> Vec<u8> {
        match self {
            Value::Text(t) => send_text(t),
            Value::Png(p, _) => send_png(p),
        }
    }
}

/// Re-encodes a Mac TIFF as PNG.
fn tiff_to_png(tiff: &[u8]) -> anyhow::Result<Vec<u8>> {
    let img = image::load_from_memory_with_format(tiff, image::ImageFormat::Tiff)?;
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(png)
}

fn mac_value(content: Content) -> Option<Value> {
    match content {
        Content::Text(t) => Some(Value::text(&t)),
        Content::Image { tiff: false, data } => Some(Value::png(data)),
        Content::Image { tiff: true, data } => match tiff_to_png(&data) {
            Ok(png) => Some(Value::png(png)),
            Err(e) => {
                tracing::warn!("clipboard: image from a Mac is unreadable: {e}");
                None
            }
        },
    }
}

struct Member<T> {
    handle: T,
    /// The fingerprint of the last value this member has (sent to it, or reported by it).
    last: Option<u64>,
    /// Has it sent its first message (the prime)?
    primed: bool,
}

/// The shared clipboard rules. Pure: it says what to send to whom; the caller does the I/O.
/// `K` is the member key, `T` is what the caller needs to send (a handle).
struct Hub<K, T> {
    value: Option<(u64, Arc<Value>)>,
    members: HashMap<K, Member<T>>,
}

/// One value for one member.
struct Relay<K, T> {
    key: K,
    handle: T,
    value: Arc<Value>,
}

impl<K: Hash + Eq + Copy, T: Clone> Hub<K, T> {
    fn new() -> Self {
        Hub { value: None, members: HashMap::new() }
    }

    fn join(&mut self, key: K, handle: T) {
        self.members.insert(key, Member { handle, last: None, primed: false });
    }

    fn leave(&mut self, key: K) {
        self.members.remove(&key);
    }

    /// A member reported its pasteboard. Returns what to send.
    #[cfg(test)]
    fn message(&mut self, key: K, value: Value) -> Vec<Relay<K, T>> {
        let fp = value.fingerprint();
        self.message_fp(key, fp, value)
    }

    /// As `message`, with the fingerprint made before the hub is locked (an image's needs a decode).
    fn message_fp(&mut self, key: K, fp: u64, value: Value) -> Vec<Relay<K, T>> {
        let others = self.members.keys().any(|k| *k != key);
        let Some(me) = self.members.get_mut(&key) else { return Vec::new() };
        me.last = Some(fp);
        if !me.primed {
            me.primed = true;
            // The prime: a new member joins the clipboard of the others, if there is one.
            return match &self.value {
                Some((hub_fp, hub_value)) if others => {
                    if *hub_fp == fp {
                        return Vec::new();
                    }
                    me.last = Some(*hub_fp);
                    vec![Relay { key, handle: me.handle.clone(), value: hub_value.clone() }]
                }
                _ => {
                    self.value = Some((fp, Arc::new(value)));
                    Vec::new()
                }
            };
        }
        if self.value.as_ref().is_some_and(|(hub_fp, _)| *hub_fp == fp) {
            return Vec::new();
        }
        let value = Arc::new(value);
        self.value = Some((fp, value.clone()));
        let mut out = Vec::new();
        for (k, m) in self.members.iter_mut() {
            if *k != key && m.last != Some(fp) {
                m.last = Some(fp);
                out.push(Relay { key: *k, handle: m.handle.clone(), value: value.clone() });
            }
        }
        out
    }
}

static HUB: LazyLock<Mutex<Hub<usize, Weak<Control>>>> = LazyLock::new(|| Mutex::new(Hub::new()));

/// Removes the member from the hub on every exit path of `run`.
struct Registration(usize);

impl Drop for Registration {
    fn drop(&mut self) {
        HUB.lock().leave(self.0);
        tracing::debug!("clipboard: Mac left the shared clipboard");
    }
}

fn too_large(v: &Value) -> bool {
    match v {
        Value::Text(t) => t.len() > MAX_SEND,
        Value::Png(p, _) => p.len() > MAX_SEND_IMAGE,
    }
}

pub(crate) fn run(shared: Arc<Shared>, control: Arc<Control>, remote: Receiver<Content>) {
    let key = Arc::as_ptr(&shared) as usize;
    HUB.lock().join(key, Arc::downgrade(&control));
    let _registration = Registration(key);
    drop(control);

    while !shared.is_stopped() {
        let content = match remote.recv_timeout(POLL) {
            Ok(c) => c,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let Some(value) = mac_value(content) else { continue };
        if matches!(&value, Value::Text(t) if t.is_empty()) {
            continue;
        }
        if too_large(&value) {
            tracing::warn!("clipboard: {} too large to share ({} bytes)", value.kind(), value.len());
            continue;
        }
        let fp = value.fingerprint();
        let sends = HUB.lock().message_fp(key, fp, value);
        if sends.is_empty() {
            continue;
        }
        let (kind, len) = (sends[0].value.kind(), sends[0].value.len());
        let wire = sends[0].value.wire();
        let mut sent = 0;
        for s in &sends {
            if let Some(c) = s.handle.upgrade() {
                tracing::debug!("clipboard: sending to member {:x}", s.key);
                c.send(&wire);
                sent += 1;
            }
        }
        tracing::info!("clipboard: {kind}, {len} bytes, relayed to {sent} Mac(s)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestHub = Hub<u32, u32>;

    fn text(s: &str) -> Value {
        Value::text(s)
    }

    fn targets(sends: &[Relay<u32, u32>]) -> Vec<u32> {
        let mut v: Vec<u32> = sends.iter().map(|s| s.key).collect();
        v.sort();
        v
    }

    fn two() -> TestHub {
        let mut h = TestHub::new();
        h.join(1, 1);
        assert!(h.message(1, text("start")).is_empty());
        h.join(2, 2);
        h
    }

    #[test]
    fn prime_of_first_member_sets_value_and_sends_nothing() {
        let mut h = TestHub::new();
        h.join(1, 1);
        assert!(h.message(1, text("a")).is_empty());
        assert_eq!(h.value.as_ref().unwrap().0, text("a").fingerprint());
    }

    #[test]
    fn change_goes_to_the_other_mac_and_echo_is_ignored() {
        let mut h = two();
        // B primes with its own value: it joins A's clipboard.
        let s = h.message(2, text("b old"));
        assert_eq!(targets(&s), vec![2]);
        let s = h.message(1, text("new"));
        assert_eq!(targets(&s), vec![2]);
        // B reports the value it just got: ignored.
        assert!(h.message(2, text("new")).is_empty());
    }

    #[test]
    fn new_member_gets_the_hub_value() {
        let mut h = two();
        let s = h.message(2, text("other"));
        assert_eq!(targets(&s), vec![2]);
        assert!(matches!(&*s[0].value, Value::Text(t) if t == "start"));
    }

    #[test]
    fn new_member_with_the_same_value_gets_nothing() {
        let mut h = two();
        assert!(h.message(2, text("start")).is_empty());
    }

    #[test]
    fn member_that_left_gets_nothing() {
        let mut h = two();
        h.message(2, text("start"));
        h.leave(2);
        assert!(h.message(1, text("x")).is_empty());
        assert!(h.message(2, text("y")).is_empty());
    }

    #[test]
    fn same_value_twice_is_sent_once() {
        let mut h = two();
        h.message(2, text("start"));
        assert_eq!(targets(&h.message(1, text("x"))), vec![2]);
        assert!(h.message(1, text("x")).is_empty());
    }

    #[test]
    fn three_macs_send_to_the_two_others() {
        let mut h = two();
        h.message(2, text("start"));
        h.join(3, 3);
        h.message(3, text("start"));
        assert_eq!(targets(&h.message(2, text("x"))), vec![1, 3]);
        assert!(h.message(1, text("x")).is_empty());
    }

    #[test]
    fn crlf_and_lf_are_the_same_value() {
        let mut h = two();
        h.message(2, text("start"));
        assert_eq!(targets(&h.message(1, text("a\r\nb"))), vec![2]);
        assert!(h.message(2, text("a\nb")).is_empty());
        assert!(h.message(1, text("a\nb")).is_empty());
    }

    fn tiny_image() -> image::RgbaImage {
        image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8 * 80, y as u8 * 120, 7, 255]))
    }

    #[test]
    fn tiff_becomes_png() {
        let img = tiny_image();
        let mut tiff = Vec::new();
        img.write_to(&mut Cursor::new(&mut tiff), image::ImageFormat::Tiff).unwrap();
        let Some(Value::Png(png, _)) = mac_value(Content::Image { tiff: true, data: tiff }) else { panic!("no png") };
        let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().into_rgba8();
        assert_eq!(back, img);
    }

    #[test]
    fn same_pixels_are_the_same_image() {
        let img = tiny_image();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut tiff = Vec::new();
        img.write_to(&mut Cursor::new(&mut tiff), image::ImageFormat::Tiff).unwrap();
        let a = mac_value(Content::Image { tiff: false, data: png }).unwrap();
        let b = mac_value(Content::Image { tiff: true, data: tiff }).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_ne!(a.fingerprint(), text("x").fingerprint());
    }
}
