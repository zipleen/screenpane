// SPDX-License-Identifier: AGPL-3.0-or-later
//! Saved Mac passwords, encrypted with a key made from the user's PIN (ADR 0008), and saved microphone pairings
//! (ADR 0010), sealed the same way.
//!
//! File: `vault` next to the settings file, normally `~/.config/screenpane/vault` (mode 0600), one line per saved Mac:
//! `v1 <host> <user> <salt> <nonce> <sealed>` (hex; host and user hex too, so any characters work), and one line
//! per Mac with a paired microphone: `m1 <host> <salt> <nonce> <sealed>`.
//! Key: Argon2id(PIN, salt; 64 MiB, 3 passes, 1 lane) -> 32 bytes. Seal: XChaCha20-Poly1305 with a random 24-byte
//! nonce; the associated data binds the entry to its host and account. A wrong PIN or a changed file fails to open.
//! Nothing here is logged; keys and opened passwords are wiped after use.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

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

fn mic_aad(host: &str) -> Vec<u8> {
    format!("screenpane-vault mic v1\n{host}").into_bytes()
}

fn key(pin: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let params = argon2::Params::new(ARGON_M_KIB, ARGON_T, ARGON_P, Some(32))
        .map_err(|e| anyhow::anyhow!("argon2 parameters: {e}"))?;
    let a = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut k = Zeroizing::new([0u8; 32]);
    a.hash_password_into(pin.as_bytes(), salt, k.as_mut()).map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(k)
}

/// A secret sealed with a key made from a PIN.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sealed {
    salt: Vec<u8>,
    nonce: Vec<u8>,
    data: Vec<u8>,
}

impl Sealed {
    /// Slow on purpose (Argon2id).
    fn seal(pin: &str, aad: &[u8], secret: &[u8]) -> Result<Self> {
        if pin.chars().count() < MIN_PIN {
            bail!("the PIN needs at least {MIN_PIN} characters");
        }
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("random numbers: {e}"))?;
        getrandom::fill(&mut nonce).map_err(|e| anyhow::anyhow!("random numbers: {e}"))?;
        let k = key(pin, &salt)?;
        let cipher = XChaCha20Poly1305::new(k.as_ref().into());
        let data = cipher.encrypt(XNonce::from_slice(&nonce), Payload { msg: secret, aad })
            .map_err(|_| anyhow::anyhow!("encrypting"))?;
        Ok(Self { salt: salt.to_vec(), nonce: nonce.to_vec(), data })
    }

    /// Fails on a wrong PIN or a changed file. Slow on purpose (Argon2id).
    fn open(&self, pin: &str, aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let k = key(pin, &self.salt)?;
        let cipher = XChaCha20Poly1305::new(k.as_ref().into());
        cipher.decrypt(XNonce::from_slice(&self.nonce), Payload { msg: &self.data, aad })
            .map(Zeroizing::new)
            .map_err(|_| anyhow::anyhow!("wrong PIN"))
    }

    fn fields(&self) -> String {
        format!("{} {} {}", hex(&self.salt), hex(&self.nonce), hex(&self.data))
    }

    fn parse(salt: &str, nonce: &str, data: &str) -> Option<Self> {
        Some(Self { salt: unhex(salt)?, nonce: unhex(nonce).filter(|n| n.len() == 24)?, data: unhex(data)? })
    }
}

/// One line of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry {
    Password { host: String, user: String, sealed: Sealed },
    Mic { host: String, sealed: Sealed },
}

fn text(s: &str) -> Option<String> {
    String::from_utf8(unhex(s)?).ok()
}

impl Entry {
    fn line(&self) -> String {
        match self {
            Entry::Password { host, user, sealed } => {
                format!("v1 {} {} {}", hex(host.as_bytes()), hex(user.as_bytes()), sealed.fields())
            }
            Entry::Mic { host, sealed } => format!("m1 {} {}", hex(host.as_bytes()), sealed.fields()),
        }
    }

    fn parse(line: &str) -> Option<Self> {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f[..] {
            ["v1", host, user, salt, nonce, data] => Some(Entry::Password { host: text(host)?, user: text(user)?,
                sealed: Sealed::parse(salt, nonce, data)? }),
            ["m1", host, salt, nonce, data] => {
                Some(Entry::Mic { host: text(host)?, sealed: Sealed::parse(salt, nonce, data)? })
            }
            _ => None,
        }
    }

    fn password(&self, host: &str, user: &str) -> Option<&Sealed> {
        match self {
            Entry::Password { host: h, user: u, sealed } if h == host && u == user => Some(sealed),
            _ => None,
        }
    }

    fn mic(&self, host: &str) -> Option<&Sealed> {
        match self {
            Entry::Mic { host: h, sealed } if h == host => Some(sealed),
            _ => None,
        }
    }
}

/// Writers take turns: passwords and pairings are saved from different threads.
static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        self.entries.iter().filter_map(|e| match e {
            Entry::Password { host, user, .. } => Some((host.clone(), user.clone())),
            Entry::Mic { .. } => None,
        }).collect()
    }

    /// The Macs with a saved microphone pairing.
    pub fn mic_hosts(&self) -> Vec<String> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Mic { host, .. } => Some(host.clone()),
            Entry::Password { .. } => None,
        }).collect()
    }

    /// A password is saved for this Mac and account.
    #[cfg(test)]
    fn has(&self, host: &str, user: &str) -> bool {
        self.entries.iter().any(|e| e.password(host, user).is_some())
    }

    /// Encrypts `password` with `pin` for this Mac and account (replacing an older one) and writes the file.
    /// Slow on purpose (Argon2id): call it off the XR thread.
    pub fn store(&mut self, host: &str, user: &str, pin: &str, password: &str) -> Result<()> {
        let sealed = Sealed::seal(pin, &aad(host, user), password.as_bytes())?;
        let entry = Entry::Password { host: host.into(), user: user.into(), sealed };
        self.change(|e| e.password(host, user).is_some(), Some(entry))
    }

    /// Opens the password for this Mac and account with `pin`. Fails on a wrong PIN or a changed file. Slow on
    /// purpose (Argon2id): call it off the XR thread.
    pub fn open(&self, host: &str, user: &str, pin: &str) -> Result<Zeroizing<String>> {
        let sealed = self.entries.iter().find_map(|e| e.password(host, user))
            .context("no saved password for this Mac")?;
        let plain = sealed.open(pin, &aad(host, user))?;
        let text = std::str::from_utf8(&plain).context("saved password is not text")?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    /// Forgets the password for this Mac and account.
    pub fn forget(&mut self, host: &str, user: &str) -> Result<()> {
        self.change(|e| e.password(host, user).is_some(), None)
    }

    /// Encrypts the microphone pairing of this Mac with `pin` (replacing an older one) and writes the file. Slow on
    /// purpose (Argon2id).
    pub fn store_mic(&mut self, host: &str, pin: &str, secret: &[u8]) -> Result<()> {
        let sealed = Sealed::seal(pin, &mic_aad(host), secret)?;
        self.change(|e| e.mic(host).is_some(), Some(Entry::Mic { host: host.into(), sealed }))
    }

    /// Opens the microphone pairing of this Mac with `pin`. Slow on purpose (Argon2id).
    pub fn open_mic(&self, host: &str, pin: &str) -> Result<Zeroizing<Vec<u8>>> {
        let sealed = self.entries.iter().find_map(|e| e.mic(host)).context("no saved pairing for this Mac")?;
        sealed.open(pin, &mic_aad(host))
    }

    /// Forgets the microphone pairing of this Mac.
    pub fn forget_mic(&mut self, host: &str) -> Result<()> {
        self.change(|e| e.mic(host).is_some(), None)
    }

    /// Replaces the entries `old` picks with `new`, in the file as it is now (another thread may have written it
    /// while a key was derived).
    fn change(&mut self, old: impl Fn(&Entry) -> bool, new: Option<Entry>) -> Result<()> {
        let _turn = WRITE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.entries = Self::load(&self.path).entries;
        let before = self.entries.len();
        self.entries.retain(|e| !old(e));
        if new.is_none() && self.entries.len() == before {
            return Ok(());
        }
        self.entries.extend(new);
        self.save()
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
    fn mic_pairings_are_sealed_and_live_next_to_passwords() {
        let path = temp("mic");
        let mut v = Vault::load(&path);
        v.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        v.store_mic("mac.local", "1357cd", b"sixty-four bytes of key").unwrap();
        let v = Vault::load(&path);
        assert_eq!(v.list(), vec![("mac.local".to_owned(), "me".to_owned())]);
        assert_eq!(v.mic_hosts(), vec!["mac.local".to_owned()]);
        assert_eq!(v.open_mic("mac.local", "1357cd").unwrap().as_slice(), b"sixty-four bytes of key");
        assert!(v.open_mic("mac.local", "2468ab").is_err(), "wrong PIN");
        assert!(v.open_mic("other.local", "1357cd").is_err(), "other Mac");
        assert_eq!(v.open("mac.local", "me", "2468ab").unwrap().as_str(), "correct horse");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&hex(b"sixty-four")), "{text}");
        // A password entry cannot be used as a pairing.
        std::fs::write(&path, text.lines().filter(|l| l.starts_with("v1")).map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            format!("m1 {} {} {} {}\n", f[1], f[3], f[4], f[5])
        }).collect::<String>()).unwrap();
        assert!(Vault::load(&path).open_mic("mac.local", "2468ab").is_err());
        let mut v = Vault::load(&path);
        v.forget_mic("mac.local").unwrap();
        assert!(Vault::load(&path).mic_hosts().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_vault_read_before_another_write_loses_nothing() {
        let path = temp("turns");
        let mut first = Vault::load(&path);
        let mut second = Vault::load(&path);
        first.store("mac.local", "me", "2468ab", "correct horse").unwrap();
        second.store_mic("mac.local", "1357cd", b"key").unwrap();
        let v = Vault::load(&path);
        assert_eq!((v.list().len(), v.mic_hosts().len()), (1, 1));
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
