# 0008 Saved passwords: encrypted with a key made from a PIN

Status: accepted 2026-11-24 (user chose "Encrypted with a PIN" over a device key file and the system keyring).
Changes the AGENTS.md rule "Saved logins need an ADR first".

## Context
- The user wants saved Macs (bookmarks) with "correct encryption for the passwords" (2026-11-24).
- AGENTS.md: secrets are typed at run time and kept in memory only, unless an ADR says otherwise. On 2026-11-23 the
  Frame had no Secret Service keyring in Game Mode.
- The password is typed on the Connect page in XR (on-screen keyboard or a Bluetooth/USB keyboard). A short PIN is
  much easier to type there than a Mac password.

## Decision
- File `~/.config/screenpane/vault`, mode 0600, separate from the settings: one entry per saved Mac (host, account).
- Key: Argon2id from the PIN with a random 16-byte salt per entry (64 MiB, 3 passes, 1 lane; crate `argon2`).
  Seal: XChaCha20-Poly1305 (crate `chacha20poly1305`) with a random 24-byte nonce (`getrandom`); the associated
  data binds the entry to its host and account. Keys and opened passwords are wiped after use (`zeroize`).
- Saving is a choice per connection ("Save password" with a PIN of at least 4 characters). The password is sealed
  only after the Mac accepted it. "Forget" on a saved Mac also removes its password.
- The slow key step runs on its own thread, never on the XR frame loop.
- Nothing about the PIN or password is logged.

## Consequences
- Someone with a copy of the vault file can try PINs offline as fast as their hardware runs Argon2id: a 4-digit PIN
  falls quickly; 6+ characters with letters is far stronger. The app cannot rate-limit an offline attack. The app
  says this next to the PIN field.
- A forgotten PIN means typing the Mac password again (the entry is replaced).
- New dependencies (all MIT OR Apache-2.0): argon2, chacha20poly1305, getrandom, zeroize.
