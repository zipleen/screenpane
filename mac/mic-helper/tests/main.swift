// SPDX-License-Identifier: AGPL-3.0-or-later
// Test tool for the helper's code (no user interface, nothing stored on disk).
//   remote-mic-test check                     unit tests: protocol test vectors, replay window, jitter buffer
//   remote-mic-test vectors                   print the test vectors of PROTOCOL.md
//   remote-mic-test keychain                  adds, reads and removes one made-up item in the login Keychain
//   remote-mic-test serve [--seconds N] [--port P] [--null]
//        a helper that forgets everything when it ends: allows every pairing request and prints its code, publishes
//        the virtual microphone while a device is connected
//        (the driver's if installed, else the one without a driver; with --null none, the audio is only measured),
//        and reports what arrived

import CryptoKit
import Foundation

var failures = 0

func check(_ ok: Bool, _ what: String, line: Int = #line) {
    if !ok {
        failures += 1
        print("FAIL line \(line): \(what)")
    }
}

// MARK: Test vectors

func vectors() -> [(String, String)] {
    let client = try! Curve25519.KeyAgreement.PrivateKey(rawRepresentation: Data(repeating: 0x11, count: 32))
    let helper = try! Curve25519.KeyAgreement.PrivateKey(rawRepresentation: Data(repeating: 0x22, count: 32))
    let helperID = Data(repeating: 0x33, count: 16)
    let name = Data("test".utf8)
    let code = "ABCDEFGH"
    let clientPub = client.publicKey.rawRepresentation
    let t = Proto.transcript(clientPub: clientPub, helperPub: helper.publicKey.rawRepresentation, helperID: helperID,
                             name: name)
    let k = Proto.pairingKeys(helper: helper, clientPub: clientPub, helperID: helperID, name: name, code: code)!
    let clientRandom = Data(repeating: 0x44, count: 16)
    let helperRandom = Data(repeating: 0x55, count: 16)
    let sessionID = Data([1, 2, 3, 4])
    let helloSigned = Proto.header(.hello) + k.deviceID + clientRandom
    let hello = helloSigned + Proto.hmac(key: k.deviceKey, helloSigned)
    let welcome = Proto.welcome(deviceKey: k.deviceKey, sessionID: sessionID, device: k.deviceID,
                                clientRandom: clientRandom, helperRandom: helperRandom)
    let s = Proto.SessionKeys(deviceKey: k.deviceKey, clientRandom: clientRandom, helperRandom: helperRandom,
                              sessionID: sessionID)
    let audio = Proto.seal(.audio, key: s.clientToHelper, sessionID: sessionID, seq: 7,
                           plain: Data(count: Proto.audioBytes))!
    let status = Proto.seal(.status, key: s.helperToClient, sessionID: sessionID, seq: 2,
                            plain: Proto.statusPlain(flags: [.micInUse, .micReady], bufferMs: 40, received: 1000,
                                                     lost: 3))!
    let bye = Proto.seal(.bye, key: s.clientToHelper, sessionID: sessionID, seq: 8, plain: Data())!
    func raw(_ key: SymmetricKey) -> String { key.withUnsafeBytes { Data($0) }.hex }
    return [
        ("client_pub", clientPub.hex),
        ("helper_pub", helper.publicKey.rawRepresentation.hex),
        ("T", t.hex),
        ("client_confirm", k.clientConfirm.hex),
        ("helper_confirm", k.helperConfirm.hex),
        ("device_key", k.deviceKey.hex),
        ("device_id", k.deviceID.hex),
        ("HELLO", hello.hex),
        ("WELCOME", welcome.hex),
        ("k_c2h", raw(s.clientToHelper)),
        ("k_h2c", raw(s.helperToClient)),
        ("SHA256(AUDIO)", Data(SHA256.hash(data: audio)).hex),
        ("STATUS", status.hex),
        ("BYE", bye.hex),
    ]
}

// MARK: Unit tests

func protocolTests() {
    // The vectors written in PROTOCOL.md: the other implementations check the same values.
    let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../PROTOCOL.md")
    let doc = (try? String(contentsOf: path.standardizedFileURL, encoding: .utf8)) ?? ""
    check(!doc.isEmpty, "PROTOCOL.md not found")
    for (name, value) in vectors() {
        check(doc.contains("\(name) = \(value)"), "vector \(name) differs from PROTOCOL.md")
    }
    // A sealed message opens with its key and type only, and not when changed.
    let key = SymmetricKey(data: Data(repeating: 9, count: 32))
    let packet = Proto.seal(.audio, key: key, sessionID: Data([1, 2, 3, 4]), seq: 5, plain: Data([1, 2, 3]))!
    let (type, body) = Proto.parse(packet)!
    check(type == .audio, "type")
    check(Proto.sealedHead(body)?.seq == 5, "seq")
    check(Proto.open(.audio, key: key, body: body) == Data([1, 2, 3]), "open")
    check(Proto.open(.bye, key: key, body: body) == nil, "the type is authenticated")
    var bad = Data(body)
    bad[bad.count - 1] ^= 1
    check(Proto.open(.audio, key: key, body: bad) == nil, "tampered")
    check(Proto.parse(Data("RMIC".utf8)) == nil, "short packet")
    check(Proto.parse(Data(count: 20)) == nil, "not ours")
    let code = Proto.newCode()
    check(code.count == 8 && code.allSatisfy { Proto.codeAlphabet.contains($0) }, "code \(code.count)")
}

func replayTests() {
    var w = ReplayWindow()
    check(w.accept(10), "first")
    check(!w.accept(10), "again")
    check(w.accept(12), "later")
    check(w.accept(11), "late once")
    check(!w.accept(11), "late twice")
    check(w.accept(100), "far ahead")
    check(!w.accept(36), "64 behind")
    check(w.accept(37), "63 behind")
    check(w.accept(100_000), "very far ahead")
    check(!w.accept(100), "old after a jump")
}

/// A frame of a 1 kHz tone, as the client sends it.
func toneFrame(_ seq: Int, amplitude: Double = 8000) -> Data {
    var d = Data()
    for i in 0..<Proto.frameSamples {
        let t = Double(seq * Proto.frameSamples + i) / Proto.sampleRate
        var v = Int16(amplitude * sin(2 * .pi * 1000 * t)).littleEndian
        withUnsafeBytes(of: &v) { d.append(contentsOf: $0) }
    }
    return d
}

func render(_ b: JitterBuffer, _ count: Int) -> [Float] {
    var out = [Float](repeating: -9, count: count)
    out.withUnsafeMutableBufferPointer { b.render(into: $0.baseAddress!, count: count) }
    return out
}

func rms(_ x: [Float]) -> Float {
    x.isEmpty ? 0 : (x.reduce(0) { $0 + $1 * $1 } / Float(x.count)).squareRoot()
}

func jitterTests() {
    let b = JitterBuffer()
    check(rms(render(b, 480)) == 0, "empty: silence")
    for i in 0..<3 { b.push(seq: UInt64(i), pcm: toneFrame(i)) }
    check(rms(render(b, 480)) == 0, "still filling: silence")
    b.push(seq: 3, pcm: toneFrame(3))
    var out = render(b, 480)
    check(rms(out) > 0.1, "plays after 40 ms: \(rms(out))")
    // Steady flow with one frame lost and two swapped: always sound, one concealed gap.
    var next = 4
    var quiet = 0
    for round in 0..<400 {
        var send = [next]
        next += 1
        if round == 100 { send = [] }  // lost
        if round == 200 { send = [next, next - 1]; next += 1 }  // two, out of order
        for s in send { b.push(seq: UInt64(s), pcm: toneFrame(s)) }
        out = render(b, 480)
        if rms(out) < 0.05 { quiet += 1 }
    }
    var st = b.stats()
    check(quiet == 0, "gaps: \(quiet)")
    check(st.underruns == 0 && st.late == 0, "underruns \(st.underruns), late \(st.late)")
    check(st.concealed >= 1, "the lost frame was replaced")
    // The sender's clock is 0.05% fast for a minute: the buffer follows by playing faster, with no skip.
    b.reset()
    var sent = 0.0
    var seq = 0
    var maxFill = 0
    for _ in 0..<6000 {
        sent += 1.0005
        while Double(seq) < sent {
            b.push(seq: UInt64(seq), pcm: toneFrame(seq))
            seq += 1
        }
        _ = render(b, 480)
        maxFill = max(maxFill, b.stats().bufferedMs)
    }
    st = b.stats()
    check(st.skipped == 0 && st.underruns == 0, "fast sender: skipped \(st.skipped), underruns \(st.underruns)")
    check(maxFill < 100 && st.bufferedMs < 80, "fast sender: buffer \(st.bufferedMs) ms, max \(maxFill)")
    // The same, slow.
    b.reset()
    sent = 0
    seq = 0
    for i in 0..<6000 {
        sent += 0.9995
        while Double(seq) < sent + 4 && (i > 0 || seq < 5) {
            b.push(seq: UInt64(seq), pcm: toneFrame(seq))
            seq += 1
        }
        _ = render(b, 480)
    }
    st = b.stats()
    check(st.underruns <= 1, "slow sender: underruns \(st.underruns)")
    // What piled up before the first sample was played is dropped, so the delay starts small.
    b.reset()
    for i in 0..<15 { b.push(seq: UInt64(i), pcm: toneFrame(i)) }
    _ = render(b, 480)
    st = b.stats()
    check(st.bufferedMs <= 31 && st.skipped == 0, "late start: \(st.bufferedMs) ms")
    // A long burst while playing is skipped, not played late.
    for i in 15..<75 { b.push(seq: UInt64(i), pcm: toneFrame(i)) }
    _ = render(b, 480)
    st = b.stats()
    check(st.bufferedMs <= 50 && st.skipped == 1, "burst: \(st.bufferedMs) ms, skipped \(st.skipped)")
    // A jump in time starts again.
    b.push(seq: 100_000, pcm: toneFrame(100_000))
    check(rms(render(b, 480)) == 0, "after a jump: filling again")
    for i in 1..<5 { b.push(seq: UInt64(100_000 + i), pcm: toneFrame(100_000 + i)) }
    check(rms(render(b, 480)) > 0.1, "after a jump: plays")
    // A stall with several bursts raises the target once, and calm lowers it again.
    b.reset()
    var n = 0
    func feed(_ frames: Int) {
        for _ in 0..<frames {
            b.push(seq: UInt64(n), pcm: toneFrame(n))
            n += 1
        }
    }
    for _ in 0..<4 {
        feed(7)
        for _ in 0..<12 { _ = render(b, 480) }
    }
    st = b.stats()
    check(st.underruns >= 3 && st.targetMs == 50, "stall: \(st.underruns) underruns, target \(st.targetMs)")
    feed(5)
    for _ in 0..<2500 {
        feed(1)
        _ = render(b, 480)
    }
    st = b.stats()
    check(st.targetMs == 40, "calm: target \(st.targetMs) ms")
    // When the sender stops, the buffer runs out and stays silent.
    for _ in 0..<20 { _ = render(b, 480) }
    check(rms(render(b, 480)) == 0, "stopped: silence")
}

// MARK: Serve

var signals: [DispatchSourceSignal] = []

/// Instead of the driver: takes the audio at 48 kHz and measures it.
final class MeasuringSink: AudioSink {
    private let buffer: JitterBuffer
    private let queue = DispatchQueue(label: "measure")
    private var timer: DispatchSourceTimer?
    private var started = DispatchTime.now()
    private var done = 0
    private var squares = 0.0
    private var sounding = 0
    private var crossings = 0
    private var last: Float = 0

    init(buffer: JitterBuffer) { self.buffer = buffer }

    let ready = false
    let inUse = false

    func cleanUp() {}

    func start() {
        queue.sync {
            guard timer == nil else { return }
            started = .now()
            done = 0
            let t = DispatchSource.makeTimerSource(queue: queue)
            t.schedule(deadline: .now(), repeating: .milliseconds(10), leeway: .milliseconds(1))
            t.setEventHandler { [self] in
                let due = Int(Double(DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) * 48e-6)
                while done + 480 <= due {
                    let out = render(buffer, 480)
                    done += 480
                    guard rms(out) > 0.001 else { continue }
                    for v in out {
                        squares += Double(v * v)
                        if v >= 0 && last < 0 { crossings += 1 }
                        last = v
                    }
                    sounding += 480
                }
            }
            t.resume()
            timer = t
        }
    }

    func stop() {
        queue.sync {
            timer?.cancel()
            timer = nil
        }
    }

    func report() -> String {
        queue.sync {
            guard sounding > 0 else { return "no sound" }
            let seconds = Double(sounding) / 48000
            return String(format: "%.2f s of sound, level %.4f rms, about %.0f Hz", seconds,
                          (squares / Double(sounding)).squareRoot(), Double(crossings) / seconds)
        }
    }
}

func serve(_ args: [String]) {
    func value(_ flag: String) -> String? {
        args.firstIndex(of: flag).flatMap { $0 + 1 < args.count ? args[$0 + 1] : nil }
    }
    let seconds = value("--seconds").flatMap(Double.init) ?? 30
    let port = value("--port").flatMap { UInt16($0) } ?? Proto.port
    let buffer = JitterBuffer()
    let measure = MeasuringSink(buffer: buffer)
    let null = args.contains("--null")
    let virtual = null ? nil : makeVirtualMic(buffer: buffer)
    let sink: AudioSink = virtual ?? measure
    let server = Server(store: MemoryStore(), helperID: Proto.random(16), buffer: buffer, sink: sink)
    // A test helper: it allows every device that asks, and prints the code.
    server.onPairing = { event in
        switch event {
        case .request(let name, let host):
            print("\(name) at \(host) asks to pair: allowed")
            if let code = server.answer(allow: true) { print("code \(Proto.display(code: code))") }
        case .paired(let name): print("paired with \(name)")
        case .ended(let why): print("pairing ended: \(why)")
        }
    }
    do {
        try server.start(port: port)
    } catch {
        print("\(error)")
        exit(1)
    }
    print("port \(port), \(virtual.map { "virtual microphone: \($0.kind)" } ?? "measuring only")")
    for number in [SIGINT, SIGTERM] {
        signal(number, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
        source.setEventHandler {
            server.stop()
            exit(0)
        }
        source.resume()
        signals.append(source)
    }
    var ticks = 0
    let timer = DispatchSource.makeTimerSource(queue: .main)
    timer.schedule(deadline: .now() + 1, repeating: 1)
    timer.setEventHandler {
        ticks += 1
        let s = server.snapshot()
        if let device = s.activeDevice {
            print("t=\(ticks) \(device) received \(s.received) lost \(s.lost) buffer \(s.buffer.bufferedMs) ms "
                + "target \(s.buffer.targetMs) underruns \(s.buffer.underruns) late \(s.buffer.late) "
                + "concealed \(s.buffer.concealed) skipped \(s.buffer.skipped) gap \(s.buffer.longestGapMs) ms"
                + (s.micInUse ? " (an app records)" : ""))
        }
        if Double(ticks) >= seconds {
            server.stop()
            if null { print(measure.report()) }
            exit(0)
        }
    }
    timer.resume()
    dispatchMain()
}

setvbuf(stdout, nil, _IOLBF, 0)
let arguments = Array(CommandLine.arguments.dropFirst())
switch arguments.first {
case "check":
    protocolTests()
    replayTests()
    jitterTests()
    print(failures == 0 ? "remote-mic-test: ok" : "remote-mic-test: \(failures) failures")
    exit(failures == 0 ? 0 : 1)
case "keychain":
    let store = KeychainStore()
    let device = PairedDevice(id: Proto.random(16), name: "remote-mic-test", key: Proto.random(32))
    check(store.add(device), "adding")
    let found = store.load().first { $0.id == device.id }
    check(found?.key == device.key && found?.name == device.name, "reading back")
    store.remove(id: device.id)
    check(!store.load().contains { $0.id == device.id }, "removing")
    print(failures == 0 ? "keychain: ok" : "keychain: \(failures) failures")
    exit(failures == 0 ? 0 : 1)
case "vectors":
    for (name, value) in vectors() { print("\(name) = \(value)") }
case "serve":
    serve(arguments)
default:
    print("usage: remote-mic-test check | vectors | keychain | serve [--seconds N] [--port P] [--null]")
    exit(2)
}
