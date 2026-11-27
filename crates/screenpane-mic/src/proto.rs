// SPDX-License-Identifier: AGPL-3.0-or-later
//! The protocol's messages and cryptography (`mac/mic-helper/PROTOCOL.md`), client side. No networking here.
//! Nothing here is logged; keys and codes are wiped after use.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

/// The helper's UDP port.
pub const PORT: u16 = 47900;
/// Samples in one AUDIO message: 10 ms of 48 kHz mono.
pub const FRAME_SAMPLES: usize = 480;
pub const SAMPLE_RATE: u32 = 48_000;
const PBKDF2_ROUNDS: u32 = 600_000;
const MAGIC: &[u8; 4] = b"RMIC";
const VERSION: u8 = 1;
const HEADER: usize = 8;
const CODE_ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PairHello = 0x01,
    PairChallenge = 0x02,
    PairProof = 0x03,
    PairOk = 0x04,
    PairWait = 0x05,
    Error = 0x0f,
    Hello = 0x10,
    Welcome = 0x11,
    Audio = 0x12,
    Status = 0x13,
    Bye = 0x14,
}

fn header(kind: Kind) -> [u8; HEADER] {
    [MAGIC[0], MAGIC[1], MAGIC[2], MAGIC[3], VERSION, kind as u8, 0, 0]
}

fn message(kind: Kind, fields: &[&[u8]]) -> Vec<u8> {
    let mut out = header(kind).to_vec();
    for f in fields {
        out.extend_from_slice(f);
    }
    out
}

/// The message type and the fields after the header, or None for anything that is not ours.
pub fn parse(packet: &[u8]) -> Option<(Kind, &[u8])> {
    let (head, body) = packet.split_at_checked(HEADER)?;
    if &head[..4] != MAGIC || head[4] != VERSION || head[6..] != [0, 0] {
        return None;
    }
    let kind = [Kind::PairHello, Kind::PairChallenge, Kind::PairProof, Kind::PairOk, Kind::PairWait, Kind::Error,
        Kind::Hello, Kind::Welcome, Kind::Audio, Kind::Status, Kind::Bye]
        .into_iter()
        .find(|k| *k as u8 == head[5])?;
    Some((kind, body))
}

/// Random bytes from the system.
pub fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|e| anyhow::anyhow!("random numbers: {e}"))?;
    Ok(out)
}

/// The pairing code as typed (`xxxx-xxxx`, any case, spaces) in its 8-character form, or None.
pub fn normalize_code(input: &str) -> Option<Zeroizing<String>> {
    let mut out = Zeroizing::new(String::with_capacity(CODE_LENGTH));
    for c in input.chars() {
        let c = match c.to_ascii_uppercase() {
            ' ' | '-' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !CODE_ALPHABET.contains(c) || out.len() == CODE_LENGTH {
            return None;
        }
        out.push(c);
    }
    (out.len() == CODE_LENGTH).then_some(out)
}

fn mac(key: &[u8], parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m
}

fn expand<const N: usize>(prk: &Hkdf<Sha256>, label: &str) -> [u8; N] {
    let mut out = [0u8; N];
    prk.expand(label.as_bytes(), &mut out).expect("short HKDF output");
    out
}

/// What pairing gives the client to keep: which helper, our id there, and the shared key.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceKey {
    pub helper_id: [u8; 16],
    pub device_id: [u8; 16],
    key: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKey(..)")
    }
}

impl DeviceKey {
    /// Bytes in [`DeviceKey::to_bytes`].
    pub const LEN: usize = 64;

    /// The secret form, to seal (never to write as is).
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(Self::LEN));
        out.extend_from_slice(&self.helper_id);
        out.extend_from_slice(&self.device_id);
        out.extend_from_slice(self.key.as_ref());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::LEN {
            return None;
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&bytes[32..]);
        Some(Self { helper_id: bytes[..16].try_into().ok()?, device_id: bytes[16..32].try_into().ok()?, key })
    }
}

/// One pairing attempt: a fresh key pair and the name the helper will show.
pub struct Pairing {
    secret: StaticSecret,
    public: [u8; 32],
    name: Vec<u8>,
}

/// The answer to a PAIR_CHALLENGE: the message to send, and what to expect back.
pub struct Proof {
    pub packet: Vec<u8>,
    /// PAIR_OK must carry this.
    helper_confirm: Hmac<Sha256>,
    key: DeviceKey,
}

impl Pairing {
    pub fn new(name: &str) -> anyhow::Result<Self> {
        let mut secret = random::<32>()?;
        let pairing = Self::with_secret(secret, name);
        secret.zeroize();
        Ok(pairing)
    }

    /// `name` is cut to 64 bytes at a character boundary.
    fn with_secret(secret: [u8; 32], name: &str) -> Self {
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret).to_bytes();
        let mut end = name.len().min(64);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        Self { secret, public, name: name.as_bytes()[..end].to_vec() }
    }

    pub fn hello(&self) -> Vec<u8> {
        message(Kind::PairHello, &[&self.public, &[self.name.len() as u8], &self.name])
    }

    /// From a PAIR_CHALLENGE's fields and the normalized code. None: not for us, or a bad key. Slow on purpose
    /// (PBKDF2).
    pub fn proof(&self, challenge: &[u8], code: &str) -> Option<Proof> {
        if challenge.len() != 80 || challenge[..32] != self.public {
            return None;
        }
        let helper_pub: [u8; 32] = challenge[32..64].try_into().ok()?;
        let helper_id: [u8; 16] = challenge[64..].try_into().ok()?;
        let shared = self.secret.diffie_hellman(&PublicKey::from(helper_pub));
        if !shared.was_contributory() {
            return None;
        }
        let t: [u8; 32] = Sha256::new()
            .chain_update(b"remote-mic v1 pair")
            .chain_update(self.public)
            .chain_update(helper_pub)
            .chain_update(helper_id)
            .chain_update([self.name.len() as u8])
            .chain_update(&self.name)
            .finalize()
            .into();
        let mut ikm = Zeroizing::new([0u8; 64]);
        ikm[..32].copy_from_slice(shared.as_bytes());
        pbkdf2::pbkdf2_hmac::<Sha256>(code.as_bytes(), &t, PBKDF2_ROUNDS, &mut ikm[32..]);
        let prk = Hkdf::<Sha256>::new(Some(&t), ikm.as_ref());
        let client_key = Zeroizing::new(expand::<32>(&prk, "client confirm"));
        let helper_key = Zeroizing::new(expand::<32>(&prk, "helper confirm"));
        let client_confirm = mac(client_key.as_ref(), &[&t]).finalize().into_bytes();
        let key = DeviceKey { helper_id, device_id: expand(&prk, "device id"),
            key: Zeroizing::new(expand(&prk, "device key")) };
        Some(Proof { packet: message(Kind::PairProof, &[&self.public, &client_confirm]),
            helper_confirm: mac(helper_key.as_ref(), &[&t]), key })
    }

    /// The key, if the PAIR_OK's fields prove that the helper knows the code.
    pub fn finish(&self, proof: &Proof, ok: &[u8]) -> Option<DeviceKey> {
        if ok.len() != 64 || ok[..32] != self.public {
            return None;
        }
        proof.helper_confirm.clone().verify_slice(&ok[32..]).ok()?;
        Some(proof.key.clone())
    }
}

/// HELLO for a new session.
pub fn hello(key: &DeviceKey, client_random: &[u8; 16]) -> Vec<u8> {
    let head = header(Kind::Hello);
    let tag = mac(key.key.as_ref(), &[&head, &key.device_id, client_random]).finalize().into_bytes();
    message(Kind::Hello, &[&key.device_id, client_random, &tag])
}

/// What a STATUS says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// An app on the Mac records from the virtual microphone.
    pub listening: bool,
    /// The virtual microphone works.
    pub mic_ready: bool,
    /// Audio waiting in the helper's buffer.
    pub buffer_ms: u16,
    pub received: u32,
    pub lost: u32,
}

/// A session's keys.
pub struct Session {
    id: [u8; 4],
    to_helper: ChaCha20Poly1305,
    from_helper: ChaCha20Poly1305,
    status_seen: Option<u64>,
}

fn nonce(seq: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&seq.to_le_bytes());
    n
}

impl Session {
    /// From a WELCOME's fields, if it answers our HELLO (`client_random`) and is authentic.
    pub fn from_welcome(key: &DeviceKey, client_random: &[u8; 16], body: &[u8]) -> Option<Self> {
        // session_id[4] device_id[16] client_random[16] helper_random[16] mac[32]
        if body.len() != 84 || body[4..20] != key.device_id || body[20..36] != client_random[..] {
            return None;
        }
        let head = header(Kind::Welcome);
        mac(key.key.as_ref(), &[&head, &body[..52]]).verify_slice(&body[52..]).ok()?;
        let mut salt = [0u8; 32];
        salt[..16].copy_from_slice(client_random);
        salt[16..].copy_from_slice(&body[36..52]);
        let prk = Hkdf::<Sha256>::new(Some(&salt), key.key.as_ref());
        let cipher = |label| {
            let k = Zeroizing::new(expand::<32>(&prk, label));
            ChaCha20Poly1305::new(Key::from_slice(k.as_ref()))
        };
        Some(Self { id: body[..4].try_into().ok()?, to_helper: cipher("client to helper"),
            from_helper: cipher("helper to client"), status_seen: None })
    }

    fn seal(&self, kind: Kind, seq: u64, plain: &[u8]) -> Vec<u8> {
        let mut out = message(kind, &[&self.id, &seq.to_le_bytes()]);
        let sealed = self.to_helper
            .encrypt(Nonce::from_slice(&nonce(seq)), Payload { msg: plain, aad: &out })
            .expect("a short message always encrypts");
        out.extend_from_slice(&sealed);
        out
    }

    /// AUDIO frame number `seq`. Never use a number twice in a session.
    pub fn audio(&self, seq: u64, samples: &[i16; FRAME_SAMPLES]) -> Vec<u8> {
        let mut plain = [0u8; FRAME_SAMPLES * 2];
        for (b, s) in plain.as_chunks_mut::<2>().0.iter_mut().zip(samples) {
            *b = s.to_le_bytes();
        }
        self.seal(Kind::Audio, seq, &plain)
    }

    pub fn bye(&self, seq: u64) -> Vec<u8> {
        self.seal(Kind::Bye, seq, &[])
    }

    /// A new, authentic STATUS of this session, from its fields.
    pub fn status(&mut self, body: &[u8]) -> Option<Status> {
        if body.len() < 28 || body[..4] != self.id {
            return None;
        }
        let seq = u64::from_le_bytes(body[4..12].try_into().ok()?);
        if self.status_seen.is_some_and(|s| seq <= s) {
            return None;
        }
        let mut aad = header(Kind::Status).to_vec();
        aad.extend_from_slice(&body[..12]);
        let plain = self.from_helper
            .decrypt(Nonce::from_slice(&nonce(seq)), Payload { msg: &body[12..], aad: &aad })
            .ok()?;
        if plain.len() != 12 {
            return None;
        }
        self.status_seen = Some(seq);
        Some(Status {
            listening: plain[0] & 1 != 0,
            mic_ready: plain[0] & 2 != 0,
            buffer_ms: u16::from_le_bytes([plain[2], plain[3]]),
            received: u32::from_le_bytes(plain[4..8].try_into().ok()?),
            lost: u32::from_le_bytes(plain[8..12].try_into().ok()?),
        })
    }
}

/// An ERROR's code. Errors are not authenticated: hints only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// No pairing is open for us: another one is, or the code ended.
    NotNow,
    WrongCode,
    UnknownDevice,
    Busy,
    /// The user said no.
    Refused,
}

/// An ERROR's fields, if they are about `reference` (the device id, or our public key while pairing).
pub fn error(body: &[u8], reference: &[u8]) -> Option<ErrorCode> {
    if body.len() != 17 || body[1..] != reference[..16.min(reference.len())] {
        return None;
    }
    Some(match body[0] {
        1 => ErrorCode::NotNow,
        2 => ErrorCode::WrongCode,
        3 => ErrorCode::UnknownDevice,
        4 => ErrorCode::Busy,
        5 => ErrorCode::Refused,
        _ => return None,
    })
}

impl Pairing {
    /// An ERROR about this pairing attempt.
    pub fn error(&self, body: &[u8]) -> Option<ErrorCode> {
        error(body, &self.public)
    }

    /// A PAIR_WAIT's fields about this attempt.
    pub fn waiting(&self, body: &[u8]) -> bool {
        body == self.public
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = include_str!("../../../mac/mic-helper/PROTOCOL.md");

    /// The value of `name = hex` in PROTOCOL.md.
    fn vector(name: &str) -> Vec<u8> {
        let line = DOC.lines().filter_map(|l| l.strip_prefix(name)?.strip_prefix(" = "))
            .find(|v| v.bytes().all(|b| b.is_ascii_hexdigit()))
            .unwrap_or_else(|| panic!("no vector {name}"));
        (0..line.len()).step_by(2).map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap()).collect()
    }

    /// The other implementation (the Swift helper) wrote these vectors: both must agree byte for byte.
    #[test]
    fn matches_the_protocol_vectors() {
        let pairing = Pairing::with_secret([0x11; 32], "test");
        assert_eq!(pairing.public.to_vec(), vector("client_pub"));
        let mut challenge = pairing.public.to_vec();
        challenge.extend(vector("helper_pub"));
        challenge.extend([0x33; 16]);
        let proof = pairing.proof(&challenge, "ABCDEFGH").unwrap();
        assert_eq!(proof.packet[HEADER + 32..], vector("client_confirm"));
        let mut ok = pairing.public.to_vec();
        ok.extend(vector("helper_confirm"));
        let key = pairing.finish(&proof, &ok).expect("the helper's proof");
        assert_eq!(key.key.to_vec(), vector("device_key"));
        assert_eq!(key.device_id.to_vec(), vector("device_id"));
        ok[40] ^= 1;
        assert!(pairing.finish(&proof, &ok).is_none(), "a helper without the code");

        let client_random = [0x44; 16];
        assert_eq!(hello(&key, &client_random), vector("HELLO"));
        let welcome = vector("WELCOME");
        let (kind, body) = parse(&welcome).unwrap();
        assert_eq!(kind, Kind::Welcome);
        assert!(Session::from_welcome(&key, &[0x45; 16], body).is_none(), "an answer to another HELLO");
        let mut tampered = body.to_vec();
        tampered[0] ^= 1;
        assert!(Session::from_welcome(&key, &client_random, &tampered).is_none());
        let mut session = Session::from_welcome(&key, &client_random, body).unwrap();
        let audio = session.audio(7, &[0; FRAME_SAMPLES]);
        assert_eq!(audio.len(), 996);
        assert_eq!(Sha256::digest(&audio).to_vec(), vector("SHA256(AUDIO)"));
        assert_eq!(session.bye(8), vector("BYE"));
        let status = vector("STATUS");
        let (_, body) = parse(&status).unwrap();
        assert_eq!(session.status(body), Some(Status { listening: true, mic_ready: true, buffer_ms: 40,
            received: 1000, lost: 3 }));
        assert_eq!(session.status(body), None, "replayed");
    }

    #[test]
    fn codes_as_typed() {
        let n = |s: &str| normalize_code(s).map(|c| c.to_string());
        assert_eq!(n("abcd-efgh").as_deref(), Some("ABCDEFGH"));
        assert_eq!(n(" o1il 0000 ").as_deref(), Some("01110000"));
        assert_eq!(n("ABCD-EFG"), None, "short");
        assert_eq!(n("ABCD-EFGHJ"), None, "long");
        assert_eq!(n("ABCD-EFGU"), None, "U is not used");
        assert_eq!(n("ABCD_EFGH"), None);
    }

    #[test]
    fn keys_round_trip_and_stay_out_of_debug() {
        let bytes: Vec<u8> = (0..64).collect();
        let k = DeviceKey::from_bytes(&bytes).unwrap();
        assert_eq!(*k.to_bytes(), bytes);
        assert_eq!(format!("{k:?}"), "DeviceKey(..)");
        assert!(DeviceKey::from_bytes(&bytes[1..]).is_none());
    }

    #[test]
    fn other_packets_are_ignored() {
        assert!(parse(b"RMIC").is_none());
        assert!(parse(&[0; 40]).is_none());
        assert!(parse(&message(Kind::Status, &[])).is_some());
        let mut wrong_version = message(Kind::Status, &[]);
        wrong_version[4] = 2;
        assert!(parse(&wrong_version).is_none());
        assert_eq!(error(&[4, 1, 1], &[1; 16]), None);
        let mut e = vec![4];
        e.extend([1; 16]);
        assert_eq!(error(&e, &[1; 16]), Some(ErrorCode::Busy));
        assert_eq!(error(&e, &[2; 16]), None, "about someone else");
    }
}
