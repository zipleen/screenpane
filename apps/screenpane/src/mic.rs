// SPDX-License-Identifier: AGPL-3.0-or-later
//! The microphone to the Mac (ADR 0010): the on/off switch, pairing with the Remote Mic helper, the saved pairing,
//! and the sender while connected. Everything slow runs on threads; `update` is called once per XR frame.
//!
//! The pairing key is secret: it stays in memory, or sealed with a PIN in the vault. Never logged.

use std::collections::HashMap;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded, unbounded};
use screenpane_mic::{DeviceKey, LinkState, MicSender, PairError, Parec, Source};
use screenpane_ui::{MicField, MicPanel, MicState, TextKey};
use tracing::{info, warn};
use zeroize::{Zeroize, Zeroizing};

use crate::vault::{MIN_PIN, Vault};

/// What the pairing thread reports.
enum PairNews {
    /// The user clicked Allow: the Mac shows a code now.
    Allowed,
    Done(Result<DeviceKey, PairError>),
}

/// A pairing in progress.
struct Pairing {
    host: String,
    news: Receiver<PairNews>,
    codes: Sender<Zeroizing<String>>,
    cancel: Arc<AtomicBool>,
    /// The Mac shows a code, and we wait for the user to type it.
    typing: bool,
    /// The PIN to save the pairing with, taken when the code is sent.
    pin: Zeroizing<String>,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A saved pairing being opened with a PIN.
struct Unlock {
    host: String,
    result: Receiver<anyhow::Result<Zeroizing<Vec<u8>>>>,
    /// Tried with the PIN of the saved password: say nothing if it does not fit.
    quiet: bool,
}

pub struct Mic {
    /// The menu's switch (saved in the settings).
    pub enabled: bool,
    vault: Option<PathBuf>,
    /// Macs with a pairing in the vault.
    saved: Vec<String>,
    /// Opened or fresh pairings, in memory, by Mac.
    keys: HashMap<String, DeviceKey>,
    /// The running sender: the Mac, the pairing it uses, the sender.
    sender: Option<(String, DeviceKey, MicSender)>,
    pairing: Option<Pairing>,
    unlock: Option<Unlock>,
    code: String,
    pin: String,
    focus: MicField,
    error: Option<String>,
}

/// The name the Mac shows for this device.
fn device_name() -> String {
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    match host.trim() {
        "" => "ScreenPane".to_owned(),
        h => format!("ScreenPane on {h}"),
    }
}

fn helper_address(host: &str) -> Option<SocketAddr> {
    (host, screenpane_mic::PORT).to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
}

/// Stops a sender off the XR thread (joining it takes a moment).
fn stop(sender: Option<(String, DeviceKey, MicSender)>) {
    if let Some((_, _, s)) = sender {
        std::thread::spawn(move || drop(s));
        info!("mic: stopped");
    }
}

impl Mic {
    /// `vault`: the vault file; None keeps pairings in memory only (--no-settings).
    pub fn new(enabled: bool, vault: Option<PathBuf>) -> Self {
        let saved = vault.as_deref().map(|p| Vault::load(p).mic_hosts()).unwrap_or_default();
        Self { enabled, vault, saved, keys: HashMap::new(), sender: None, pairing: None, unlock: None,
            code: String::new(), pin: String::new(), focus: MicField::Code, error: None }
    }

    /// The menu's switch.
    pub fn switch(&mut self, on: bool) {
        info!("mic: {}", if on { "on" } else { "off" });
        self.enabled = on;
        self.error = None;
    }

    /// Asks the helper on `host` to pair; the user then clicks Allow on the Mac.
    pub fn pair(&mut self, host: &str) {
        let Some(address) = helper_address(host) else {
            self.error = Some(format!("Cannot find {host}."));
            return;
        };
        self.clear_fields();
        self.error = None;
        self.focus = MicField::Code;
        let (news_tx, news) = unbounded();
        let (codes, codes_rx) = bounded::<Zeroizing<String>>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        info!("mic: asking {host} to pair");
        std::thread::spawn(move || {
            let pending = match screenpane_mic::request_pairing(address, &device_name(), &c) {
                Ok(p) => p,
                Err(e) => {
                    let _ = news_tx.send(PairNews::Done(Err(e)));
                    return;
                }
            };
            let _ = news_tx.send(PairNews::Allowed);
            // The channel closes when the pairing is dropped (cancelled).
            while let Ok(code) = codes_rx.recv() {
                let result = pending.confirm(&code);
                let again = matches!(result, Err(PairError::WrongCode | PairError::BadCode));
                if news_tx.send(PairNews::Done(result)).is_err() || !again {
                    return;
                }
            }
        });
        self.pairing = Some(Pairing { host: host.to_owned(), news, codes, cancel, typing: false,
            pin: Zeroizing::new(String::new()) });
    }

    pub fn cancel(&mut self) {
        self.pairing = None;
        self.error = None;
        self.clear_fields();
    }

    /// The typed code goes to the Mac.
    pub fn confirm(&mut self) {
        let Some(p) = self.pairing.as_mut().filter(|p| p.typing) else { return };
        if screenpane_mic::normalize_code(&self.code).is_none() {
            self.error = Some(PairError::BadCode.to_string());
            self.focus = MicField::Code;
            return;
        }
        if !self.pin.is_empty() && self.pin.chars().count() < MIN_PIN {
            self.error = Some(format!("A PIN needs {MIN_PIN} characters or more (or leave it empty)."));
            self.focus = MicField::Pin;
            return;
        }
        p.pin = Zeroizing::new(self.pin.clone());
        if p.codes.try_send(Zeroizing::new(self.code.clone())).is_ok() {
            p.typing = false;
            self.error = None;
        }
    }

    /// Opens the saved pairing of `host` with the typed PIN.
    pub fn unlock_typed(&mut self, host: &str) {
        if self.pin.is_empty() {
            self.error = Some("Type the PIN.".into());
            return;
        }
        let pin = Zeroizing::new(std::mem::take(&mut self.pin));
        self.start_unlock(host, pin, false);
    }

    /// Tries the PIN that opened (or saves) the Mac's password: often the same one.
    pub fn unlock_with(&mut self, host: &str, pin: &str) {
        if !self.keys.contains_key(host) && self.saved.iter().any(|h| h == host) && !pin.is_empty() {
            self.start_unlock(host, Zeroizing::new(pin.to_owned()), true);
        }
    }

    fn start_unlock(&mut self, host: &str, pin: Zeroizing<String>, quiet: bool) {
        let Some(path) = self.vault.clone() else { return };
        let (tx, result) = bounded(1);
        let h = host.to_owned();
        std::thread::spawn(move || {
            let _ = tx.send(Vault::load(&path).open_mic(&h, &pin));
        });
        self.unlock = Some(Unlock { host: host.to_owned(), result, quiet });
        self.error = None;
    }

    /// Removes the pairing of `host` here (the Mac keeps its side until removed there).
    pub fn forget(&mut self, host: &str) {
        if self.sender.as_ref().is_some_and(|(h, ..)| h == host) {
            stop(self.sender.take());
        }
        self.keys.remove(host);
        self.saved.retain(|h| h != host);
        if let Some(path) = &self.vault
            && let Err(e) = Vault::load(path).forget_mic(host)
        {
            warn!("mic: forgetting the pairing: {e:#}");
        }
        self.error = None;
        self.clear_fields();
    }

    fn clear_fields(&mut self) {
        self.code.zeroize();
        self.pin.zeroize();
    }

    /// The fields take typed keys now.
    pub fn typing(&self, host: Option<&str>) -> bool {
        match &self.pairing {
            Some(p) => p.typing,
            None => host.is_some_and(|h| !self.keys.contains_key(h) && self.saved.iter().any(|s| s == h))
                && self.unlock.is_none(),
        }
    }

    pub fn focus(&mut self, field: MicField) {
        self.focus = field;
    }

    /// A typed key. Enter sends the code or the PIN (`host`: the connected Mac).
    pub fn key(&mut self, key: TextKey, host: Option<&str>) {
        let pairing = self.pairing.is_some();
        let field = if pairing && self.focus == MicField::Code { &mut self.code } else { &mut self.pin };
        match key {
            TextKey::Char(c) if field.chars().count() < 64 => field.push(c),
            TextKey::Char(_) => {}
            TextKey::Backspace => {
                field.pop();
            }
            TextKey::Tab if pairing => {
                self.focus = if self.focus == MicField::Code { MicField::Pin } else { MicField::Code };
            }
            TextKey::Tab => {}
            TextKey::Enter => match host {
                _ if pairing => self.confirm(),
                Some(h) => self.unlock_typed(h),
                None => {}
            },
        }
    }

    fn pairing_news(&mut self) {
        let Some(p) = self.pairing.as_mut() else { return };
        match p.news.try_recv() {
            Ok(PairNews::Allowed) => p.typing = true,
            Ok(PairNews::Done(Ok(key))) => {
                let host = p.host.clone();
                let pin = std::mem::take(&mut p.pin);
                info!("mic: paired with {host}");
                self.save(&host, pin, &key);
                self.keys.insert(host, key);
                self.enabled = true;
                self.pairing = None;
                self.error = None;
                self.clear_fields();
            }
            Ok(PairNews::Done(Err(e))) => {
                warn!("mic: pairing: {e}");
                let again = matches!(e, PairError::WrongCode | PairError::BadCode);
                self.error = Some(e.to_string());
                if again {
                    p.typing = true;
                    self.focus = MicField::Code;
                    self.code.zeroize();
                } else {
                    self.pairing = None;
                    self.clear_fields();
                }
            }
            Err(TryRecvError::Disconnected) => self.pairing = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Seals the new pairing with the PIN, if one was given (off the XR thread).
    fn save(&mut self, host: &str, pin: Zeroizing<String>, key: &DeviceKey) {
        // An older saved pairing no longer works.
        self.saved.retain(|h| h != host);
        let Some(path) = self.vault.clone() else { return };
        let (host, secret) = (host.to_owned(), key.to_bytes());
        if !pin.is_empty() {
            self.saved.push(host.clone());
        }
        std::thread::spawn(move || {
            let mut vault = Vault::load(&path);
            let result = if pin.is_empty() { vault.forget_mic(&host) } else { vault.store_mic(&host, &pin, &secret) };
            match result {
                Ok(()) if !pin.is_empty() => info!("mic: pairing with {host} saved (encrypted with the PIN)"),
                Ok(()) => {}
                Err(e) => warn!("mic: saving the pairing: {e:#}"),
            }
        });
    }

    fn unlock_news(&mut self) {
        let Some(u) = &self.unlock else { return };
        let result = match u.result.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.unlock = None;
                return;
            }
        };
        let u = self.unlock.take().expect("unlock");
        match result.map(|bytes| DeviceKey::from_bytes(&bytes)) {
            Ok(Some(key)) => {
                info!("mic: saved pairing of {} opened", u.host);
                self.keys.insert(u.host, key);
            }
            Ok(None) => self.error = Some("The saved pairing is damaged: pair again.".into()),
            Err(e) if !u.quiet => self.error = Some(format!("{e:#}")),
            Err(_) => {}
        }
    }

    /// Once per frame. `host`: the Mac we are connected to (None: not connected). Starts and stops the sender.
    pub fn update(&mut self, host: Option<&str>) {
        self.pairing_news();
        self.unlock_news();
        let wanted = host.filter(|_| self.enabled).and_then(|h| Some((h, self.keys.get(h)?)));
        match wanted {
            // A new Mac, or a new pairing with it.
            Some((h, key)) if self.sender.as_ref().is_none_or(|(s, k, _)| s != h || k != key) => {
                let key = key.clone();
                stop(self.sender.take());
                let started = helper_address(h).ok_or_else(|| anyhow::anyhow!("cannot find {h}")).and_then(|a| {
                    MicSender::start(a, key.clone(), Box::new(|| Ok(Box::new(Parec::start()?) as Box<dyn Source>)))
                });
                match started {
                    Ok(s) => {
                        info!("mic: sending to {h}");
                        self.sender = Some((h.to_owned(), key, s));
                    }
                    Err(e) => {
                        warn!("mic: {e:#}");
                        self.error = Some(format!("{e:#}"));
                        self.enabled = false;
                    }
                }
            }
            Some(_) => {}
            None => stop(self.sender.take()),
        }
    }

    /// What the menu's Mic tab shows (`host`: the connected Mac).
    pub fn state(&self, host: Option<&str>) -> MicState {
        let status = match (host, self.enabled, &self.sender) {
            (None, ..) => "Connect to a Mac first.".to_owned(),
            (_, false, _) => "Off.".to_owned(),
            (_, true, None) => "Not paired with this Mac yet.".to_owned(),
            (_, true, Some((_, _, s))) => match s.state() {
                LinkState::Connecting => "Connecting to Remote Mic on the Mac\u{2026}".to_owned(),
                LinkState::NoAnswer => "No answer from Remote Mic. Is it running on the Mac?".to_owned(),
                LinkState::Busy => "Another device is the Mac's microphone now.".to_owned(),
                LinkState::UnknownDevice => "The Mac no longer knows this pairing: pair again.".to_owned(),
                LinkState::Live(s) if !s.mic_ready => "The Mac could not make its microphone.".to_owned(),
                LinkState::Live(s) if s.listening => "Live: an app on the Mac is listening.".to_owned(),
                LinkState::Live(_) => "Live: choose \"Remote Microphone\" in the Mac's call app.".to_owned(),
                LinkState::CaptureFailed(why) => format!("Cannot record the microphone: {why}"),
            },
        };
        let panel = match (&self.pairing, host) {
            (Some(p), _) if p.typing => MicPanel::Code { code: self.code.clone(), pin_len: self.pin.chars().count(),
                focus: self.focus },
            (Some(p), _) if !self.code.is_empty() => MicPanel::Working(format!("Checking the code with {}\u{2026}",
                p.host)),
            (Some(_), _) => MicPanel::Waiting,
            (None, Some(h)) if self.keys.contains_key(h) => MicPanel::Paired,
            (None, Some(_)) if self.unlock.is_some() => MicPanel::Working("Opening the saved pairing\u{2026}".into()),
            (None, Some(h)) if self.saved.iter().any(|s| s == h) => MicPanel::Locked {
                pin_len: self.pin.chars().count() },
            (None, Some(_)) => MicPanel::Unpaired,
            (None, None) => MicPanel::NoMac,
        };
        let status = match &panel {
            MicPanel::Locked { .. } if self.enabled => "The saved pairing needs its PIN.".to_owned(),
            _ => status,
        };
        MicState { enabled: self.enabled, status, panel, error: self.error.clone() }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        // At the end of the app: wait for the sender, so the Mac hears the goodbye.
        self.sender = None;
        self.clear_fields();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> DeviceKey {
        DeviceKey::from_bytes(&[5; DeviceKey::LEN]).unwrap()
    }

    #[test]
    fn panels_follow_the_pairing() {
        let mut m = Mic::new(false, None);
        assert_eq!(m.state(None).panel, MicPanel::NoMac);
        let s = m.state(Some("mac.local"));
        assert_eq!((s.panel, s.status.as_str()), (MicPanel::Unpaired, "Off."));
        assert!(!m.typing(Some("mac.local")));
        m.keys.insert("mac.local".into(), key());
        assert_eq!(m.state(Some("mac.local")).panel, MicPanel::Paired);
        m.forget("mac.local");
        assert_eq!(m.state(Some("mac.local")).panel, MicPanel::Unpaired);
    }

    #[test]
    fn a_saved_pairing_asks_for_its_pin_and_opens() {
        let dir = std::env::temp_dir().join(format!("screenpane-mic-unlock-{}", std::process::id()));
        let path = dir.join("vault");
        Vault::load(&path).store_mic("mac.local", "2468", &key().to_bytes()).unwrap();
        let mut m = Mic::new(false, Some(path));
        assert_eq!(m.state(Some("mac.local")).panel, MicPanel::Locked { pin_len: 0 });
        assert!(m.typing(Some("mac.local")));
        for c in "9999".chars() {
            m.key(TextKey::Char(c), Some("mac.local"));
        }
        assert_eq!(m.state(Some("mac.local")).panel, MicPanel::Locked { pin_len: 4 });
        let wait = |m: &mut Mic| {
            while m.unlock.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(20));
                m.update(None);
            }
        };
        m.key(TextKey::Enter, Some("mac.local"));
        wait(&mut m);
        assert_eq!(m.state(Some("mac.local")).error.as_deref(), Some("wrong PIN"));
        // The PIN of the saved password, tried quietly.
        m.unlock_with("mac.local", "1111");
        wait(&mut m);
        assert_eq!(m.state(Some("mac.local")).error, None);
        m.unlock_with("mac.local", "2468");
        wait(&mut m);
        assert_eq!(m.state(Some("mac.local")).panel, MicPanel::Paired);
        let _ = std::fs::remove_dir_all(dir);
    }
}
