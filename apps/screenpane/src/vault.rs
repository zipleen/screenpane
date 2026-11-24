// SPDX-License-Identifier: AGPL-3.0-or-later
//! Saved Mac passwords, encrypted with a key made from the user's PIN (ADR 0008).
//!
//! File: `vault` next to the settings file, normally `~/.config/screenpane/vault` (mode 0600), one line per saved Mac:
//! `v1 <host> <user> <salt> <nonce> <sealed>` (hex; host and user hex too, so any characters work).
//! Key: Argon2id(PIN, salt; 64 MiB, 3 passes, 1 lane) -> 32 bytes. Seal: XChaCha20-Poly1305 with a random 24-byte
//! nonce; the associated data binds the entry to its host and account. A wrong PIN or a changed file fails to open.
//! Nothing here is logged; keys and opened passwords are wiped after use.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, Zeroizing};

/// Argon2id cost (memory in KiB, passes, lanes). About half a second on the Frame (unverified estimate).
const ARGON_M_KIB: u32 = 64 * 1024;
const ARGON_T: u32 = 3;
const ARGON_P: u32 = 1;

/// A PIN must have at least this many characters.
pub const MIN_PIN: usize = 4;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn aad(host: &str, user: &str) -> Vec<u8> {
    format!("screenpane-vault v1\n{host}\n{user}").into_bytes()
}

fn key(pin: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let params = argon2::Params::new(ARGON_M_KIB, ARGON_T, ARGON_P, Some(32))
        .map_err(|e| anyhow::anyhow!("argon2 parameters: {e}"))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut k = Zeroizing::new([0u8; 32]);
    a.hash_password_into(pin.as_bytes(), salt, k.as_mut()).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(k)
}

/// One sealed password.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    host: String,
    user: String,
    salt: Vec<u8>,
    nonce: Vec<u8>,
    sealed: Vec<u8>,
}

impl Entry {
    fn line(&self) -> String {
        format!("v1 {} {} {} {} {}", hex(self.host.as_bytes()), hex(self.user.as_bytes()), hex(&self.salt),
            hex(&self.nonce), hex(&self.sealed))
    }

    fn parse(line: &str) -> Option<Self> {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [v, host, user, salt, nonce, sealed] = f[..] else { return None };
        if v != "v1" {
            return None;
        }
        Some(Entry {
            host: String::from_utf8(unhex(host)?).ok()?,
            user: String::from_utf8(unhex(user)?).ok()?,
            salt: unhex(salt)?,
            nonce: unhex(nonce).filter(|n| n.len() == 24)?,
            sealed: unhex(sealed)?,
        })
    }
}

/// The vault file.
pub struct Vault {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Vault {
    /// Reads the file (missing: empty). Lines that do not parse are dropped.
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self { path: path.to_owned(), entries: text.lines().filter_map(Entry::parse).collect() }
    }

    /// The (host, account) pairs with a saved password.
    pub fn list(&self) -> Vec<(String, String)> {
        self.entries.iter().map(|e| (e.host.clone(), e.user.clone())).collect()
    }

    /// A password is saved for this Mac and account.
    #[cfg(test)]
    fn has(&self, host: &str, user: &str) -> bool {
        self.entries.iter().any(|e| e.host == host && e.user == user)
    }

    /// Encrypts `password` with `pin` for this Mac and account (replacing an older one) and writes the file.
    /// Slow on purpose (Argon2id): call it off the XR thread.
    pub fn store(&mut self, host: &str, user: &str, pin: &str, password: &str) -> Result<()> {
        if pin.chars().count() < MIN_PIN {
            bail!("the PIN needs at least {MIN_PIN} characters");
        }
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("random numbers: {e}"))?;
        getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("random numbers: {e}"))?;
        let k = key(pin, &salt)?;
        let cipher = XChaCha20Poly1305::new(k.as_ref().into());
        let sealed = cipher.encrypt(XNonce::from_slice(&nonce),
            Payload { msg: password.as_bytes(), aad: &aad(host, user) })
            .map_err(|_| anyhow::anyhow!("encrypting the password"))?;
        self.entries.retain(|e| !(e.host == host && e.user == user));
        self.entries.push(Entry { host: host.into(), user: user.into(), salt: salt.to_vec(), nonce: nonce.to_vec(),
            sealed });
        self.save()
    }

    /// Opens the password for this Mac and account with `pin`. Fails on a wrong PIN or a changed file. Slow on
    /// purpose (Argon2id): call it off the XR thread.
    pub fn open(&self, host: &str, user: &str, pin: &str) -> Result<Zeroizing<String>> {
        let e = self.entries.iter().find(|e| e.host == host && e.user == user)
            .context("no saved password for this Mac")?;
        let k = key(pin, &e.salt)?;
        let cipher = XChaCha20Poly1305::new(k.as_ref().into());
        let mut plain = cipher.decrypt(XNonce::from_slice(&e.nonce), Payload { msg: &e.sealed, aad: &aad(host, user) })
            .map_err(|_| anyhow::anyhow!("wrong PIN"))?;
        let out = String::from_utf8(plain.clone()).context("saved password is not text");
        plain.zeroize();
        Ok(Zeroizing::new(out?))
    }

    /// Forgets the password for this Mac and account.
    pub fn forget(&mut self, host: &str, user: &str) -> Result<()> {
        let before = self.entries.len();
        self.entries.retain(|e| !(e.host == host && e.user == user));
        if self.entries.len() != before { self.save() } else { Ok(()) }
    }

    /// Writes the file with mode 0600 (a temporary file, then a rename).
    fn save(&self) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let tmp = self.path.with_extension("tmp");
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)
            .with_context(|| format!("writing {}", tmp.display()))?;
        for e in &self.entries {
            writeln!(f, "{}", e.line())?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, &self.path).with_context(|| format!("writing {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("screenpane-vault-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("vault")
    }

    #[test]
    fn stores_and_opens_with_the_right_pin_only() {
        let path = temp("roundtrip");
        let mut v = Vault::load(&path);
        assert!(!v.has("mac.local", "me"));
        v.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        let v = Vault::load(&path);
        assert!(v.has("mac.local", "me"));
        assert_eq!(v.open("mac.local", "me", "2468ab").unwrap().as_str(), "correct horse");
        assert!(v.open("mac.local", "me", "2468ac").is_err(), "wrong PIN");
        assert!(v.open("mac.local", "you", "2468ab").is_err(), "other account");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn file_is_private_and_never_holds_the_password() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp("private");
        let mut v = Vault::load(&path);
        v.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("correct horse") && !text.contains(&hex(b"correct horse")), "{text}");
        assert!(!text.contains("2468ab"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_changed_entry_does_not_open_and_moving_it_to_another_mac_fails() {
        let path = temp("tamper");
        let mut v = Vault::load(&path);
        v.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        // Flip one bit of the sealed data.
        let text = std::fs::read_to_string(&path).unwrap();
        let last = text.trim_end().chars().last().unwrap();
        let flipped = if last == '0' { '1' } else { '0' };
        std::fs::write(&path, format!("{}{flipped}\n", &text.trim_end()[..text.trim_end().len() - 1])).unwrap();
        assert!(Vault::load(&path).open("mac.local", "me", "2468ab").is_err());
        // The same sealed data under another host name.
        let mut v = Vault::load(&path);
        v.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        let moved = std::fs::read_to_string(&path).unwrap()
            .replace(&hex(b"mac.local"), &hex(b"evil.local"));
        std::fs::write(&path, moved).unwrap();
        assert!(Vault::load(&path).open("evil.local", "me", "2468ab").is_err(), "bound to its host");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn short_pin_is_refused_and_forget_removes() {
        let path = temp("forget");
        let mut v = Vault::load(&path);
        assert!(v.store("mac.local", "me", "12", "x").is_err());
        v.store("mac.local", "me", "1234", "x").unwrap();
        v.forget("mac.local", "me").unwrap();
        assert!(!Vault::load(&path).has("mac.local", "me"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
