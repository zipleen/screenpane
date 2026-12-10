# Remote Mic protocol, version 1

A client (a headset, a phone) sends its microphone to the helper on a Mac, over the local network.

- Transport: UDP, one datagram per message. Helper port: **47900**. The client uses any port.
- The helper answers from the address the client sent to. A client should still take an answer from any address
  with port 47900: a Mac can have two addresses in one network, and helpers before 1.2 let the system choose.
- All integers are little-endian. `||` means "followed by".
- Cryptography: X25519, SHA-256, HMAC-SHA256, HKDF-SHA256 (RFC 5869), PBKDF2-HMAC-SHA256, ChaCha20-Poly1305
  (RFC 8439). All are in Apple CryptoKit / CommonCrypto and in the RustCrypto crates.
- Compare MACs in constant time. Ignore any datagram that is too short, too long or not valid.

## Header (8 bytes, every message)

| Bytes | Field |
|---|---|
| 4 | `52 4D 49 43` ("RMIC") |
| 1 | version: `01` |
| 1 | message type |
| 2 | zero |

| Type | Name | Direction |
|---|---|---|
| `01` | PAIR_HELLO | client to helper |
| `02` | PAIR_CHALLENGE | helper to client |
| `03` | PAIR_PROOF | client to helper |
| `04` | PAIR_OK | helper to client |
| `05` | PAIR_WAIT | helper to client |
| `0F` | ERROR | helper to client |
| `10` | HELLO | client to helper |
| `11` | WELCOME | helper to client |
| `12` | AUDIO | client to helper |
| `13` | STATUS | helper to client |
| `14` | BYE | client to helper |

The fields below come after the header.

## Pairing (once per client)

1. The user chooses "pair" on the client. The client asks the helper (PAIR_HELLO).
2. The helper shows "*name* wants to be a microphone of this Mac" with **Allow** and **Deny**.
3. After Allow, the helper shows a **code** and answers the client (PAIR_CHALLENGE).
4. The user types the code on the client. Both sides derive the same key and store it.

The code has 8 characters from the Crockford base32 alphabet `0123456789ABCDEFGHJKMNPQRSTVWXYZ`, written
`XXXX-XXXX`. The client makes it upper case, removes spaces and `-`, and reads `O` as `0`, and `I` and `L` as `1`.
Anything else, or a length that is not 8, is a typing error. The code works for 2 minutes, for the one client that
asked, and for at most 5 tries. The helper has one pairing request open at a time.

| Message | Fields |
|---|---|
| PAIR_HELLO | `client_pub[32]`, `name_len u8` (0 to 64), `name[name_len]` (UTF-8, shown to the user) |
| PAIR_WAIT | `client_pub[32]` (the user has not answered yet) |
| PAIR_CHALLENGE | `client_pub[32]`, `helper_pub[32]`, `helper_id[16]` |
| PAIR_PROOF | `client_pub[32]`, `client_confirm[32]` |
| PAIR_OK | `client_pub[32]`, `helper_confirm[32]` |

`client_pub` and `helper_pub` are fresh X25519 public keys. Refuse an all-zero shared secret.

```
T         = SHA256("remote-mic v1 pair" || client_pub || helper_pub || helper_id || name_len || name)
stretched = PBKDF2-HMAC-SHA256(password = code (8 ASCII bytes), salt = T, iterations = 600000, 32 bytes)
PRK       = HKDF-Extract(salt = T, ikm = X25519_shared || stretched)
client_confirm = HMAC(HKDF-Expand(PRK, "client confirm", 32), T)
helper_confirm = HMAC(HKDF-Expand(PRK, "helper confirm", 32), T)
device_key     = HKDF-Expand(PRK, "device key", 32)
device_id      = HKDF-Expand(PRK, "device id", 16)
```

The helper checks `client_confirm`, then stores `device_id`, `device_key` and `name`. The client checks
`helper_confirm`, then stores `helper_id`, `device_id` and `device_key`. A client that does not get a valid
`helper_confirm` stores nothing.

Timing for the client:
- Send PAIR_HELLO every 500 ms until PAIR_CHALLENGE. PAIR_WAIT means: keep going (give up after 60 s). No answer
  at all for 5 s: the helper is not there. If the client stops asking for 5 s, the helper withdraws the question.
- Send PAIR_PROOF every 500 ms until PAIR_OK or ERROR (give up after 10 s).
- After ERROR "wrong code", the user may type it again: send a new PAIR_PROOF with the same key pair.

The helper answers a repeated message with the same answer; a repeated wrong proof counts once.

## Session

| Message | Fields |
|---|---|
| HELLO | `device_id[16]`, `client_random[16]`, `mac[32]` |
| WELCOME | `session_id[4]`, `device_id[16]`, `client_random[16]`, `helper_random[16]`, `mac[32]` |

`client_random` and `helper_random` are fresh random bytes. Both `mac` fields are
`HMAC(device_key, header || all fields before mac)`.

```
PRK   = HKDF-Extract(salt = client_random || helper_random, ikm = device_key)
k_c2h = HKDF-Expand(PRK, "client to helper", 32)
k_h2c = HKDF-Expand(PRK, "helper to client", 32)
```

The client sends HELLO every 500 ms until WELCOME, then starts sending AUDIO. The helper makes a session active
when its first valid AUDIO arrives (so a replayed HELLO changes nothing); the virtual microphone appears then.
The session ends at BYE, or after 10 s without audio; the microphone disappears then. While another device sends audio (a valid
packet in the last 2 s), the helper answers HELLO with ERROR "busy". A new session of the same device replaces the
old one.

### Sealed messages (AUDIO, STATUS, BYE)

Fields: `session_id[4]`, `seq u64`, `sealed[n + 16]`.

- ChaCha20-Poly1305 with `k_c2h` (AUDIO, BYE) or `k_h2c` (STATUS).
- Nonce: 4 zero bytes || `seq`. Never use one `seq` twice with one key.
- Associated data: header || `session_id` || `seq` (20 bytes).
- The receiver drops a `seq` it has seen, or one 64 or more behind the highest seen.

### AUDIO

Plain text: **480 samples**, signed 16-bit little-endian, mono, 48000 Hz (10 ms, 960 bytes). The datagram is
996 bytes. `seq` starts at 0 and goes up by 1 for each frame of 10 ms; the helper uses it to place the frame in
time. Send one frame every 10 ms, as it is captured. A client may pause; if it knows how long, it may skip that
many `seq` values.

### STATUS

The helper sends it every 500 ms while the session gets audio. Plain text, 12 bytes:

| Bytes | Field |
|---|---|
| 1 | flags: bit 0 = an app on the Mac records from the microphone; bit 1 = the virtual microphone works |
| 1 | zero |
| 2 | audio waiting in the helper's buffer, ms |
| 4 | frames received in this session |
| 4 | frames lost or too late |

If no STATUS comes for 3 s, the client sends HELLO again (the helper may have restarted).

### BYE

Plain text: empty. `seq`: the next unused value. The helper ends the session. Send it two or three times.

## ERROR

Fields: `code u8`, `ref[16]` (the first 16 bytes of `client_pub` while pairing, else `device_id`). Errors are **not
authenticated**: anyone on the network can send one. Show them as hints; never delete a key because of one.

| Code | Meaning |
|---|---|
| 1 | not now: no pairing is open for this client (another one is, or the code ended): start again |
| 2 | wrong code |
| 3 | unknown device: pair again |
| 4 | busy: another device is using the microphone |
| 5 | refused: the user chose Deny, or closed the window (the address is refused for 60 s after Deny) |

## What this protects, and what not

- Audio and status are encrypted and authenticated. Recorded packets cannot be replayed: every session has new
  keys from both sides' random numbers.
- Someone who only listens during pairing learns nothing about the code or the key (X25519).
- Nothing is paired unless the user clicks Allow and types the code that the Mac shows.
- Someone who actively sits between the two during pairing must find the 40-bit code with PBKDF2 within the
  2 minutes the code works. That is not practical.
- Anyone on the network can disturb it (drop or flood packets). Packet sizes and times are visible.

## Test vectors

Inputs: `client_priv` = 32 bytes `11`, `helper_priv` = 32 bytes `22`, `helper_id` = 16 bytes `33`,
`name` = `test`, code `ABCD-EFGH`, `client_random` = 16 bytes `44`, `helper_random` = 16 bytes `55`,
`session_id` = `01 02 03 04`. AUDIO with `seq` = 7 and a plain text of 960 zero bytes.

```
client_pub = 7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13
helper_pub = 0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20
T = 5facb8f2c6759db9700761fab3d299047ad8f84a55ccedfeb6bae995d4de6174
client_confirm = 6d5275a73948ad304466680264cdb1e6d021155773e9f8461cae3c51a3150b37
helper_confirm = 62d7961c0a69c5d245f915032fc0ae4e2816f0c9a2b5a891436f7d2aed24fc8e
device_key = 66887585f908bdc2e9edd68e53d2f91c1f07e8b47af98b4a787e34fb157a7ecc
device_id = 2c30aeed13d10736e2abb13582cd0306
HELLO = 524d4943011000002c30aeed13d10736e2abb13582cd0306444444444444444444444444444444445a7391b7e3b001f93b331bfac1ded5d499336d0563900fa22371bdfa4c85492f
WELCOME = 524d494301110000010203042c30aeed13d10736e2abb13582cd030644444444444444444444444444444444555555555555555555555555555555559cf6284ea2f13514cc6ad68cd26cd51695c1c29f7bd5c41d444fea146734d15b
k_c2h = 69aaaf2534be8e22c03c23a79f41bc9e344e6519c2c349b6109ef792eb752a6d
k_h2c = f632d41814dcb2d1a17ce16a3063045956ac0d230cbf68e7c3700c2b74c2b6d0
SHA256(AUDIO) = 6726448f1591226e1a7927e7c8865d3fbbe07840dcd20267340a049f6c3b272a
STATUS = 524d4943011300000102030402000000000000008313a43d85ef3caa6b9eb5a6a38f109799f3cdfb91da4805d32ec3ea
BYE = 524d494301140000010203040800000000000000af6c6cd8ccdb0b8a4e30842270b95e74
```

`SHA256(AUDIO)` is the SHA-256 of the whole AUDIO datagram. STATUS has `seq` = 2, flags 3, buffer 40 ms,
received 1000, lost 3. BYE has `seq` = 8.
