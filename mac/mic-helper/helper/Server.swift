// SPDX-License-Identifier: AGPL-3.0-or-later
// The UDP side of the helper: pairing, sessions, received audio, status. Everything runs on one serial queue.
// Nothing secret (code, keys, audio) is ever logged.

import CryptoKit
import Foundation
import os

final class Server: @unchecked Sendable {
    /// How long a code works after the user allowed the device.
    static let pairingSeconds = 120.0
    static let pairingTries = 5
    /// A request the device stops repeating for this long is withdrawn.
    static let requestSilence = 5.0
    /// After "Deny", the same address is refused for this long.
    static let refusedSeconds = 60.0
    /// Another device gets "busy" while the active one sent audio within this time.
    static let busyAfter = 2.0
    /// The session ends after this long without audio.
    static let silenceLimit = 10.0
    private static let maxPending = 16

    private struct Address {
        var storage: sockaddr_storage
        var length: socklen_t

        var host: String {
            var name = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            var s = storage
            let ok = withUnsafePointer(to: &s) { p in
                p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    getnameinfo($0, length, &name, socklen_t(name.count), nil, 0, NI_NUMERICHOST)
                }
            }
            return ok == 0 ? String(cString: name).replacingOccurrences(of: "::ffff:", with: "") : "?"
        }
    }

    /// The one pairing request open at a time: first the user is asked, then the code is shown.
    private struct Request {
        let client: Data
        let name: Data
        let host: String
        var address: Address
        var lastAsked = Date()
        // Set when the user allowed it.
        var key: Curve25519.KeyAgreement.PrivateKey?
        var challenge: Data?
        var code = ""
        var expires = Date.distantFuture
        var tries = 0
        var proof: Data?  // the one being checked, or the last one checked
        var answer: Data?  // nil while the key is derived
        var checking = false
    }

    private struct Session {
        let device: Data
        let keys: Proto.SessionKeys
        let clientRandom: Data
        let welcome: Data
        var address: Address
        let created = Date()
        var window = ReplayWindow()
        var lastAudio = Date.distantPast
        var firstSeq: UInt64 = 0
        var received: UInt64 = 0
        var statusSeq: UInt64 = 0
    }

    /// What the app shows.
    struct Snapshot {
        var listening = false
        var micReady = false
        var micInUse = false
        var activeDevice: String?
        var activeHost: String?
        var received: UInt64 = 0
        var lost: UInt64 = 0
        var buffer = JitterBuffer().stats()
        var devices: [(id: Data, name: String)] = []
        var pairingSecondsLeft: Int?
    }

    enum PairingEvent {
        /// A device wants to pair: ask the user, then call `answer`.
        case request(name: String, host: String)
        case paired(name: String)
        /// The request is over without a pairing: why.
        case ended(String)
    }

    /// Set before `start`. Called on the main queue.
    var onPairing: ((PairingEvent) -> Void)?

    private let queue = DispatchQueue(label: "org.remotemic.net", qos: .userInteractive)
    private let log = Logger(subsystem: "org.remotemic.helper", category: "net")
    private let store: PairedStore
    private let helperID: Data
    private let buffer: JitterBuffer
    private let sink: AudioSink
    private var socketFD: Int32 = -1
    private var source: DispatchSourceRead?
    private var timer: DispatchSourceTimer?
    private var devices: [Data: PairedDevice] = [:]
    private var request: Request?
    private var refused: [String: Date] = [:]  // by address
    /// The answer of the last pairing, kept so that a lost PAIR_OK can be sent again.
    private var finished: (client: Data, proof: Data, answer: Data, until: Date)?
    private var pending: [Data: Session] = [:]  // by device id
    private var active: Session?

    init(store: PairedStore, helperID: Data, buffer: JitterBuffer, sink: AudioSink) {
        self.store = store
        self.helperID = helperID
        self.buffer = buffer
        self.sink = sink
    }

    // MARK: Socket

    struct SocketError: Error, CustomStringConvertible {
        let description: String
    }

    /// Opens the port (IPv4 and IPv6) and starts answering.
    func start(port: UInt16 = Proto.port) throws {
        try queue.sync {
            for d in store.load() { devices[d.id] = d }
            let fd = socket(AF_INET6, SOCK_DGRAM, 0)
            guard fd >= 0 else { throw SocketError(description: "socket: \(String(cString: strerror(errno)))") }
            var off: Int32 = 0
            setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &off, socklen_t(MemoryLayout<Int32>.size))
            var address = sockaddr_in6()
            address.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
            address.sin6_family = sa_family_t(AF_INET6)
            address.sin6_port = port.bigEndian
            address.sin6_addr = in6addr_any
            let bound = withUnsafePointer(to: &address) { p in
                p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    bind(fd, $0, socklen_t(MemoryLayout<sockaddr_in6>.size))
                }
            }
            guard bound == 0 else {
                let why = String(cString: strerror(errno))
                close(fd)
                throw SocketError(description: "UDP port \(port): \(why)")
            }
            _ = fcntl(fd, F_SETFL, O_NONBLOCK)
            socketFD = fd
            let read = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
            read.setEventHandler { [weak self] in self?.receive() }
            read.setCancelHandler { close(fd) }
            read.resume()
            source = read
            let tick = DispatchSource.makeTimerSource(queue: queue)
            tick.schedule(deadline: .now() + 0.5, repeating: 0.5, leeway: .milliseconds(50))
            tick.setEventHandler { [weak self] in self?.tick() }
            tick.resume()
            timer = tick
            sink.cleanUp()
            log.info("listening on UDP port \(port), \(self.devices.count) paired device(s)")
        }
    }

    func stop() {
        queue.sync {
            endSession("the helper stops")
            sink.stop()
            source?.cancel()
            timer?.cancel()
            source = nil
            timer = nil
            socketFD = -1
        }
    }

    private func receive() {
        var data = [UInt8](repeating: 0, count: 2048)
        while socketFD >= 0 {
            var address = Address(storage: sockaddr_storage(), length: socklen_t(MemoryLayout<sockaddr_storage>.size))
            let n = withUnsafeMutablePointer(to: &address.storage) { p in
                p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    recvfrom(socketFD, &data, data.count, 0, $0, &address.length)
                }
            }
            if n < 0 { return }
            handle(Data(data[0..<n]), from: address)
        }
    }

    private func send(_ packet: Data, to address: Address) {
        var a = address.storage
        _ = packet.withUnsafeBytes { bytes in
            withUnsafePointer(to: &a) { p in
                p.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    sendto(socketFD, bytes.baseAddress, bytes.count, 0, $0, address.length)
                }
            }
        }
    }

    private func handle(_ packet: Data, from address: Address) {
        guard let (type, body) = Proto.parse(packet) else { return }
        switch type {
        case .pairHello: pairHello(body, address)
        case .pairProof: pairProof(body, address)
        case .hello: hello(body, address)
        case .audio, .bye: sealed(type, body, address)
        case .pairWait, .pairChallenge, .pairOK, .welcome, .status, .error: break  // our own kinds of message
        }
    }

    // MARK: Pairing

    private func tell(_ event: PairingEvent) {
        if let onPairing {
            DispatchQueue.main.async { onPairing(event) }
        }
    }

    /// The user's decision about the open request. Allowed: the code to show, else nil.
    @discardableResult
    func answer(allow: Bool) -> String? {
        queue.sync {
            guard var r = request, r.key == nil else { return nil }
            guard allow else {
                refused[r.host] = Date().addingTimeInterval(Self.refusedSeconds)
                send(Proto.error(.refused, ref: r.client), to: r.address)
                request = nil
                log.info("pairing refused")
                return nil
            }
            let key = Curve25519.KeyAgreement.PrivateKey()
            let challenge = Proto.header(.pairChallenge) + r.client + key.publicKey.rawRepresentation + helperID
            r.key = key
            r.challenge = challenge
            r.code = Proto.newCode()
            r.expires = Date().addingTimeInterval(Self.pairingSeconds)
            request = r
            send(challenge, to: r.address)
            log.info("pairing allowed: showing a code")
            return r.code
        }
    }

    /// The user closed the pairing window.
    func cancelPairing() {
        queue.sync {
            if let r = request {
                send(Proto.error(.refused, ref: r.client), to: r.address)
                request = nil
            }
        }
    }

    private func endRequest(_ event: PairingEvent) {
        request = nil
        tell(event)
    }

    private func pairHello(_ body: Data, _ address: Address) {
        guard body.count >= 33 else { return }
        let client = Data(body.prefix(32))
        let nameLength = Int(body[body.startIndex + 32])
        guard nameLength <= 64, body.count == 33 + nameLength else { return }
        let name = Data(body.dropFirst(33))
        let host = address.host
        if let until = refused[host], Date() < until {
            send(Proto.error(.refused, ref: client), to: address)
            return
        }
        if var r = request, r.client == client {
            r.lastAsked = Date()
            r.address = address
            request = r
            send(r.challenge ?? (Proto.header(.pairWait) + client), to: address)
            return
        }
        // One request at a time; the same device may start again (it has a new key pair then).
        if let r = request, r.host != host {
            send(Proto.error(.notNow, ref: client), to: address)
            return
        }
        request = Request(client: client, name: name, host: host, address: address)
        send(Proto.header(.pairWait) + client, to: address)
        log.info("pairing asked by \(host, privacy: .public)")
        tell(.request(name: printableName(name), host: host))
    }

    private func pairProof(_ body: Data, _ address: Address) {
        guard body.count == 64 else { return }
        let client = Data(body.prefix(32))
        let proof = Data(body.suffix(32))
        if let f = finished, f.client == client, f.proof == proof, Date() < f.until {
            send(f.answer, to: address)
            return
        }
        guard var r = request, r.client == client, let key = r.key, Date() < r.expires else {
            send(Proto.error(.notNow, ref: client), to: address)
            return
        }
        r.address = address
        r.lastAsked = Date()
        if r.proof == proof || r.checking {
            // A repeat: answer it once the key is derived. A wrong one counts once.
            request = r
            if r.proof == proof, let answer = r.answer { send(answer, to: address) }
            return
        }
        // Every new proof is one try at the code, counted before the slow check.
        guard r.tries < Self.pairingTries else { return }
        r.tries += 1
        r.proof = proof
        r.answer = nil
        r.checking = true
        request = r
        let (name, code, id) = (r.name, r.code, helperID)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let keys = Proto.pairingKeys(helper: key, clientPub: client, helperID: id, name: name, code: code)
            self?.queue.async { self?.checked(client: client, proof: proof, keys: keys, code: code) }
        }
    }

    private func checked(client: Data, proof: Data, keys: Proto.PairingKeys?, code: String) {
        guard var r = request, r.client == client, r.code == code else { return }
        r.checking = false
        guard let keys, constantTimeEqual(keys.clientConfirm, proof) else {
            let answer = Proto.error(.wrongCode, ref: client)
            r.answer = answer
            request = r
            send(answer, to: r.address)
            log.warning("pairing: wrong code from \(r.host, privacy: .public)")
            if r.tries >= Self.pairingTries {
                log.warning("pairing ended: too many wrong codes")
                endRequest(.ended("Too many wrong codes."))
            }
            return
        }
        let name = printableName(r.name)
        let device = PairedDevice(id: keys.deviceID, name: name, key: keys.deviceKey)
        guard store.add(device) else {
            endRequest(.ended("Could not save the key in the Keychain."))
            return
        }
        devices[device.id] = device
        let answer = Proto.header(.pairOK) + client + keys.helperConfirm
        finished = (client, proof, answer, Date().addingTimeInterval(30))
        send(answer, to: r.address)
        log.info("paired with \(name, privacy: .public) at \(r.host, privacy: .public)")
        endRequest(.paired(name: name))
    }

    private func printableName(_ raw: Data) -> String {
        let text = String(decoding: raw, as: UTF8.self).unicodeScalars
            .filter { !CharacterSet.controlCharacters.contains($0) }
        let name = String(String.UnicodeScalarView(text)).trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? "device" : name
    }

    private func constantTimeEqual(_ a: Data, _ b: Data) -> Bool {
        a.count == b.count && zip(a, b).reduce(0) { $0 | ($1.0 ^ $1.1) } == 0
    }

    func removeDevice(id: Data) {
        queue.sync {
            store.remove(id: id)
            devices[id] = nil
            pending[id] = nil
            if active?.device == id { endSession("the device was removed") }
        }
    }

    // MARK: Sessions

    private func busy(for device: Data) -> Bool {
        guard let active else { return false }
        return active.device != device && Date().timeIntervalSince(active.lastAudio) < Self.busyAfter
    }

    private func hello(_ body: Data, _ address: Address) {
        guard let opened = Proto.openHello(body, deviceKey: { devices[$0]?.key }) else { return }
        guard opened.known, let device = devices[opened.device] else {
            send(Proto.error(.unknownDevice, ref: opened.device), to: address)
            return
        }
        if busy(for: device.id) {
            send(Proto.error(.busy, ref: device.id), to: address)
            return
        }
        if var p = pending[device.id], p.clientRandom == opened.clientRandom {
            p.address = address
            pending[device.id] = p
            send(p.welcome, to: address)
            return
        }
        if pending.count >= Self.maxPending, pending[device.id] == nil { return }
        let sessionID = Proto.random(4)
        let helperRandom = Proto.random(16)
        let welcome = Proto.welcome(deviceKey: device.key, sessionID: sessionID, device: device.id,
                                    clientRandom: opened.clientRandom, helperRandom: helperRandom)
        let keys = Proto.SessionKeys(deviceKey: device.key, clientRandom: opened.clientRandom,
                                     helperRandom: helperRandom, sessionID: sessionID)
        pending[device.id] = Session(device: device.id, keys: keys, clientRandom: opened.clientRandom,
                                     welcome: welcome, address: address)
        send(welcome, to: address)
    }

    private func sealed(_ type: Proto.MessageType, _ body: Data, _ address: Address) {
        guard let head = Proto.sealedHead(body) else { return }
        if var s = active, s.keys.sessionID == head.sessionID,
           let plain = Proto.open(type, key: s.keys.clientToHelper, body: body) {
            guard s.window.accept(head.seq) else { return }
            if type == .bye {
                endSession("the device stopped")
                return
            }
            guard plain.count == Proto.audioBytes else { return }
            s.address = address
            s.lastAudio = Date()
            s.firstSeq = min(s.firstSeq, head.seq)
            s.received += 1
            active = s
            buffer.push(seq: head.seq, pcm: plain)
            return
        }
        // The first audio of a new session makes it the active one.
        guard type == .audio,
              var s = pending.values.first(where: { $0.keys.sessionID == head.sessionID }),
              let plain = Proto.open(type, key: s.keys.clientToHelper, body: body),
              plain.count == Proto.audioBytes
        else { return }
        if busy(for: s.device) {
            send(Proto.error(.busy, ref: s.device), to: address)
            return
        }
        pending[s.device] = nil
        _ = s.window.accept(head.seq)
        s.address = address
        s.lastAudio = Date()
        s.firstSeq = head.seq
        s.received = 1
        active = s
        buffer.reset()
        buffer.push(seq: head.seq, pcm: plain)
        sink.start()
        let name = devices[s.device]?.name ?? "device"
        log.info("audio from \(name, privacy: .public) at \(address.host, privacy: .public)")
    }

    private func endSession(_ why: String) {
        guard active != nil else { return }
        active = nil
        sink.stop()
        buffer.reset()
        log.info("session ended: \(why, privacy: .public)")
    }

    private func lost(_ s: Session) -> UInt64 {
        guard let high = s.window.highest, high >= s.firstSeq else { return 0 }
        let expected = high - s.firstSeq + 1
        return expected > s.received ? expected - s.received : 0
    }

    private func tick() {
        if let r = request {
            if r.key == nil, Date().timeIntervalSince(r.lastAsked) > Self.requestSilence {
                endRequest(.ended("The device stopped asking."))
            } else if Date() >= r.expires {
                log.info("pairing ended: time ran out")
                endRequest(.ended("Time ran out."))
            }
        }
        refused = refused.filter { Date() < $0.value }
        pending = pending.filter { Date().timeIntervalSince($0.value.created) < 30 }
        guard var s = active else { return }
        let silent = Date().timeIntervalSince(s.lastAudio)
        if silent > Self.silenceLimit {
            endSession("no audio for \(Int(Self.silenceLimit)) s")
            return
        }
        sink.start()  // again after an audio server restart
        guard silent < 1 else { return }
        var flags: Proto.StatusFlags = []
        if sink.inUse { flags.insert(.micInUse) }
        if sink.ready { flags.insert(.micReady) }
        let stats = buffer.stats()
        let plain = Proto.statusPlain(flags: flags, bufferMs: UInt16(clamping: stats.bufferedMs),
                                      received: UInt32(clamping: s.received), lost: UInt32(clamping: lost(s)))
        if let packet = Proto.seal(.status, key: s.keys.helperToClient, sessionID: s.keys.sessionID,
                                   seq: s.statusSeq, plain: plain) {
            send(packet, to: s.address)
        }
        s.statusSeq += 1
        active = s
    }

    func snapshot() -> Snapshot {
        queue.sync {
            var snap = Snapshot()
            snap.listening = socketFD >= 0
            snap.micReady = sink.ready
            snap.micInUse = sink.inUse
            if let s = active {
                snap.activeDevice = devices[s.device]?.name
                snap.activeHost = s.address.host
                snap.received = s.received
                snap.lost = lost(s)
            }
            snap.buffer = buffer.stats()
            snap.devices = devices.values.map { (id: $0.id, name: $0.name) }.sorted { $0.name < $1.name }
            if let r = request, r.key != nil {
                snap.pairingSecondsLeft = max(0, Int(r.expires.timeIntervalSinceNow))
            }
            return snap
        }
    }
}
