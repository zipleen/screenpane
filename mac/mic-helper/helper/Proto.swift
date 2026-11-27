// SPDX-License-Identifier: AGPL-3.0-or-later
// The Remote Mic protocol (../PROTOCOL.md): messages and cryptography. No networking here.

import CommonCrypto
import CryptoKit
import Foundation

enum Proto {
    static let port: UInt16 = 47900
    static let magic: [UInt8] = [0x52, 0x4D, 0x49, 0x43]  // "RMIC"
    static let version: UInt8 = 1
    static let headerSize = 8
    static let frameSamples = 480
    static let audioBytes = frameSamples * 2
    static let sampleRate = 48000.0
    static let pbkdf2Rounds: UInt32 = 600_000
    static let codeAlphabet = Array("0123456789ABCDEFGHJKMNPQRSTVWXYZ")
    static let codeLength = 8

    enum MessageType: UInt8 {
        case pairHello = 0x01, pairChallenge = 0x02, pairProof = 0x03, pairOK = 0x04, pairWait = 0x05
        case error = 0x0F
        case hello = 0x10, welcome = 0x11, audio = 0x12, status = 0x13, bye = 0x14
    }

    enum ErrorCode: UInt8 {
        case notNow = 1, wrongCode = 2, unknownDevice = 3, busy = 4, refused = 5
    }

    struct StatusFlags: OptionSet {
        let rawValue: UInt8
        static let micInUse = StatusFlags(rawValue: 1)
        static let micReady = StatusFlags(rawValue: 2)
    }

    static func header(_ type: MessageType) -> Data {
        Data(magic + [version, type.rawValue, 0, 0])
    }

    /// The message type and the fields after the header, or nil for anything that is not ours.
    static func parse(_ packet: Data) -> (MessageType, Data)? {
        let p = Data(packet)  // indices from 0
        guard p.count >= headerSize, Array(p.prefix(4)) == magic, p[4] == version, p[6] == 0, p[7] == 0,
              let type = MessageType(rawValue: p[5])
        else { return nil }
        return (type, Data(p.dropFirst(headerSize)))
    }

    static func random(_ count: Int) -> Data {
        var bytes = [UInt8](repeating: 0, count: count)
        let status = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
        precondition(status == errSecSuccess, "no random numbers")
        return Data(bytes)
    }

    static func error(_ code: ErrorCode, ref: Data) -> Data {
        header(.error) + Data([code.rawValue]) + Data(ref.prefix(16))
    }

    // MARK: Pairing

    /// A new pairing code (40 random bits).
    static func newCode() -> String {
        String(random(codeLength).map { codeAlphabet[Int($0 & 31)] })
    }

    /// The code as shown: XXXX-XXXX.
    static func display(code: String) -> String {
        "\(code.prefix(4))-\(code.suffix(code.count - 4))"
    }

    static func transcript(clientPub: Data, helperPub: Data, helperID: Data, name: Data) -> Data {
        var h = SHA256()
        h.update(data: Data("remote-mic v1 pair".utf8))
        h.update(data: clientPub)
        h.update(data: helperPub)
        h.update(data: helperID)
        h.update(data: Data([UInt8(name.count)]))
        h.update(data: name)
        return Data(h.finalize())
    }

    static func pbkdf2(password: Data, salt: Data, rounds: UInt32) -> Data {
        var out = Data(count: 32)
        let status = out.withUnsafeMutableBytes { o in
            password.withUnsafeBytes { p in
                salt.withUnsafeBytes { s in
                    CCKeyDerivationPBKDF(CCPBKDFAlgorithm(kCCPBKDF2),
                                         p.baseAddress?.assumingMemoryBound(to: CChar.self), password.count,
                                         s.baseAddress?.assumingMemoryBound(to: UInt8.self), salt.count,
                                         CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256), rounds,
                                         o.baseAddress?.assumingMemoryBound(to: UInt8.self), 32)
                }
            }
        }
        precondition(status == kCCSuccess, "PBKDF2 failed")
        return out
    }

    struct PairingKeys {
        let clientConfirm: Data
        let helperConfirm: Data
        let deviceKey: Data
        let deviceID: Data
    }

    /// Slow on purpose (PBKDF2): run it off the network queue. nil: a bad public key.
    static func pairingKeys(helper: Curve25519.KeyAgreement.PrivateKey, clientPub: Data, helperID: Data, name: Data,
                            code: String) -> PairingKeys? {
        guard let peer = try? Curve25519.KeyAgreement.PublicKey(rawRepresentation: clientPub),
              let shared = try? helper.sharedSecretFromKeyAgreement(with: peer)
        else { return nil }
        let sharedBytes = shared.withUnsafeBytes { Data($0) }
        guard sharedBytes.contains(where: { $0 != 0 }) else { return nil }
        let t = transcript(clientPub: clientPub, helperPub: helper.publicKey.rawRepresentation, helperID: helperID,
                           name: name)
        let stretched = pbkdf2(password: Data(code.utf8), salt: t, rounds: pbkdf2Rounds)
        let prk = HKDF<SHA256>.extract(inputKeyMaterial: SymmetricKey(data: sharedBytes + stretched), salt: t)
        func expand(_ label: String, _ count: Int) -> Data {
            HKDF<SHA256>.expand(pseudoRandomKey: prk, info: Data(label.utf8), outputByteCount: count)
                .withUnsafeBytes { Data($0) }
        }
        func mac(_ key: Data) -> Data { hmac(key: key, t) }
        return PairingKeys(clientConfirm: mac(expand("client confirm", 32)),
                           helperConfirm: mac(expand("helper confirm", 32)),
                           deviceKey: expand("device key", 32), deviceID: expand("device id", 16))
    }

    static func hmac(key: Data, _ message: Data) -> Data {
        Data(HMAC<SHA256>.authenticationCode(for: message, using: SymmetricKey(data: key)))
    }

    static func verifyHMAC(key: Data, _ message: Data, _ mac: Data) -> Bool {
        HMAC<SHA256>.isValidAuthenticationCode(mac, authenticating: message, using: SymmetricKey(data: key))
    }

    // MARK: Session

    struct SessionKeys {
        let sessionID: Data
        let clientToHelper: SymmetricKey
        let helperToClient: SymmetricKey

        init(deviceKey: Data, clientRandom: Data, helperRandom: Data, sessionID: Data) {
            let prk = HKDF<SHA256>.extract(inputKeyMaterial: SymmetricKey(data: deviceKey),
                                           salt: clientRandom + helperRandom)
            func expand(_ label: String) -> SymmetricKey {
                SymmetricKey(data: HKDF<SHA256>.expand(pseudoRandomKey: prk, info: Data(label.utf8),
                                                       outputByteCount: 32).withUnsafeBytes { Data($0) })
            }
            self.sessionID = sessionID
            clientToHelper = expand("client to helper")
            helperToClient = expand("helper to client")
        }
    }

    /// A valid HELLO: (device id, client random).
    static func openHello(_ body: Data, deviceKey: (Data) -> Data?) -> (device: Data, clientRandom: Data, known: Bool)? {
        guard body.count == 16 + 16 + 32 else { return nil }
        let device = Data(body.prefix(16))
        let clientRandom = Data(body.dropFirst(16).prefix(16))
        guard let key = deviceKey(device) else { return (device, clientRandom, false) }
        let signed = header(.hello) + body.prefix(32)
        guard verifyHMAC(key: key, signed, Data(body.suffix(32))) else { return nil }
        return (device, clientRandom, true)
    }

    static func welcome(deviceKey: Data, sessionID: Data, device: Data, clientRandom: Data, helperRandom: Data) -> Data {
        let signed = header(.welcome) + sessionID + device + clientRandom + helperRandom
        return signed + hmac(key: deviceKey, signed)
    }

    static func nonce(_ seq: UInt64) -> ChaChaPoly.Nonce {
        var n = Data(count: 4)
        withUnsafeBytes(of: seq.littleEndian) { n.append(contentsOf: $0) }
        return try! ChaChaPoly.Nonce(data: n)
    }

    /// AUDIO, STATUS or BYE.
    static func seal(_ type: MessageType, key: SymmetricKey, sessionID: Data, seq: UInt64, plain: Data) -> Data? {
        var head = header(type) + sessionID
        withUnsafeBytes(of: seq.littleEndian) { head.append(contentsOf: $0) }
        guard let box = try? ChaChaPoly.seal(plain, using: key, nonce: nonce(seq), authenticating: head) else {
            return nil
        }
        return head + box.ciphertext + box.tag
    }

    /// The session id and sequence number of a sealed message (not yet authenticated).
    static func sealedHead(_ body: Data) -> (sessionID: Data, seq: UInt64)? {
        let b = Data(body)
        guard b.count >= 4 + 8 + 16 else { return nil }
        let seq = b.dropFirst(4).prefix(8).reversed().reduce(UInt64(0)) { $0 << 8 | UInt64($1) }
        return (Data(b.prefix(4)), seq)
    }

    static func open(_ type: MessageType, key: SymmetricKey, body: Data) -> Data? {
        let b = Data(body)
        guard let head = sealedHead(b) else { return nil }
        let sealed = Data(b.dropFirst(12))
        let aad = header(type) + b.prefix(12)
        guard let box = try? ChaChaPoly.SealedBox(nonce: nonce(head.seq), ciphertext: sealed.dropLast(16),
                                                  tag: sealed.suffix(16))
        else { return nil }
        return try? ChaChaPoly.open(box, using: key, authenticating: aad)
    }

    static func statusPlain(flags: StatusFlags, bufferMs: UInt16, received: UInt32, lost: UInt32) -> Data {
        var d = Data([flags.rawValue, 0])
        withUnsafeBytes(of: bufferMs.littleEndian) { d.append(contentsOf: $0) }
        withUnsafeBytes(of: received.littleEndian) { d.append(contentsOf: $0) }
        withUnsafeBytes(of: lost.littleEndian) { d.append(contentsOf: $0) }
        return d
    }
}

/// Which sequence numbers were seen: a number is accepted once, and not 64 or more behind the highest.
struct ReplayWindow {
    private(set) var highest: UInt64?
    private var seen: UInt64 = 0  // bit i: highest - i was seen

    mutating func accept(_ seq: UInt64) -> Bool {
        guard let high = highest else {
            highest = seq
            seen = 1
            return true
        }
        if seq > high {
            let step = seq - high
            seen = step >= 64 ? 0 : seen << step
            seen |= 1
            highest = seq
            return true
        }
        let back = high - seq
        if back >= 64 || seen & (1 << back) != 0 { return false }
        seen |= 1 << back
        return true
    }
}

extension Data {
    var hex: String { map { String(format: "%02x", $0) }.joined() }

    init?(hex: String) {
        guard hex.count % 2 == 0 else { return nil }
        var out = Data()
        var i = hex.startIndex
        while i < hex.endIndex {
            let j = hex.index(i, offsetBy: 2)
            guard let b = UInt8(hex[i..<j], radix: 16) else { return nil }
            out.append(b)
            i = j
        }
        self = out
    }
}
