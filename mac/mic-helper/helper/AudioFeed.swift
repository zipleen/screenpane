// SPDX-License-Identifier: AGPL-3.0-or-later
// Where the received audio goes. The virtual microphone exists only while a device is connected. This file: the
// interface, the choice between the two virtual microphones, and the one that uses the driver (it plays the jitter buffer into the driver's hidden feed device; playing into an
// output-only device needs no microphone permission). TapMic.swift: the one without a driver.

import CoreAudio
import Foundation
import os

/// Where the received audio goes. The server calls it on its own queue.
protocol AudioSink: AnyObject {
    /// The virtual microphone exists and gets the audio.
    var ready: Bool { get }
    /// An app records from the virtual microphone.
    var inUse: Bool { get }
    /// Called once before the server listens: removes what an earlier run may have left.
    func cleanUp()
    /// Audio is coming: show the microphone and play into it. Safe to call often.
    func start()
    /// The device went away: remove the microphone.
    func stop()
}

/// The driver's microphone if the driver is installed, else the one without a driver (ADR 0010).
func makeVirtualMic(buffer: JitterBuffer) -> AudioSink & VirtualMic {
    AudioFeed.find(uid: AudioFeed.feedUID) != kAudioObjectUnknown ? AudioFeed(buffer: buffer) : TapMic(buffer: buffer)
}

protocol VirtualMic {
    /// For the menu: how the microphone is made.
    var kind: String { get }
}

final class AudioFeed: AudioSink, VirtualMic {
    static let feedUID = "RemoteMic:Feed"
    static let micUID = "RemoteMic:Mic"
    let kind = "driver"
    private let buffer: JitterBuffer
    private let queue = DispatchQueue(label: "org.remotemic.audio", qos: .userInteractive)
    private let log = Logger(subsystem: "org.remotemic.helper", category: "audio")
    private var device = AudioDeviceID(kAudioObjectUnknown)
    private var proc: AudioDeviceIOProcID?

    init(buffer: JitterBuffer) {
        self.buffer = buffer
    }

    static func find(uid: String) -> AudioDeviceID {
        var address = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
                                                 mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var cfUID = uid as CFString
        var device = AudioDeviceID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        let status = withUnsafeMutablePointer(to: &cfUID) { q in
            AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address,
                                       UInt32(MemoryLayout<CFString>.size), q, &size, &device)
        }
        return status == noErr ? device : AudioDeviceID(kAudioObjectUnknown)
    }

    /// The driver shows the microphone while the feed plays.
    var ready: Bool { proc != nil && Self.find(uid: Self.micUID) != kAudioObjectUnknown }

    var inUse: Bool { Self.running(Self.find(uid: Self.micUID)) }

    /// An app does audio input or output with this device.
    static func running(_ device: AudioDeviceID) -> Bool {
        guard device != kAudioObjectUnknown else { return false }
        var address = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyDeviceIsRunningSomewhere,
                                                 mScope: kAudioObjectPropertyScopeGlobal,
                                                 mElement: kAudioObjectPropertyElementMain)
        var running: UInt32 = 0
        var size = UInt32(MemoryLayout<UInt32>.size)
        return AudioObjectGetPropertyData(device, &address, 0, nil, &size, &running) == noErr && running != 0
    }

    func cleanUp() {}

    /// Starts playing, or starts again if the device changed (the audio server restarted). Safe to call often.
    func start() {
        let found = Self.find(uid: Self.feedUID)
        if proc != nil && found == device { return }
        stop()
        guard found != kAudioObjectUnknown else { return }
        let buffer = self.buffer
        var newProc: AudioDeviceIOProcID?
        var status = AudioDeviceCreateIOProcIDWithBlock(&newProc, found, queue) { _, _, _, output, _ in
            for out in UnsafeMutableAudioBufferListPointer(output) {
                guard let data = out.mData, out.mNumberChannels == 1 else { continue }
                buffer.render(into: data.assumingMemoryBound(to: Float.self),
                              count: Int(out.mDataByteSize) / MemoryLayout<Float>.size)
            }
        }
        guard status == noErr, let newProc else {
            log.error("opening the virtual microphone's feed: \(status)")
            return
        }
        status = AudioDeviceStart(found, newProc)
        guard status == noErr else {
            log.error("starting the virtual microphone's feed: \(status)")
            AudioDeviceDestroyIOProcID(found, newProc)
            return
        }
        device = found
        proc = newProc
        log.info("feeding the virtual microphone")
    }

    func stop() {
        guard let proc else { return }
        AudioDeviceStop(device, proc)
        AudioDeviceDestroyIOProcID(device, proc)
        self.proc = nil
        device = AudioDeviceID(kAudioObjectUnknown)
        log.info("stopped feeding")
    }
}
