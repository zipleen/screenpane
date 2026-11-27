// SPDX-License-Identifier: AGPL-3.0-or-later
// A virtual microphone without a driver and without administrator rights (macOS 14.2 and later): the helper plays
// the received audio from its own process, muted, taps only that process (a Core Audio process tap), and publishes
// a public aggregate device whose input is the tap. Apps see it as a microphone. It exists while a device is
// connected.
//
// Measured on macOS 27 (ADR 0010): another process records the audio at the level sent; a program that captures
// all system audio hears it too; after a forced kill the device and the tap stay until `cleanUp` removes them.

import CoreAudio
import Foundation
import os

final class TapMic: AudioSink, VirtualMic {
    static let uid = "org.remotemic.tapmic"
    static let name = "Remote Microphone"
    private static let tapName = "Remote Mic feed"
    private static let system = AudioObjectID(kAudioObjectSystemObject)

    let kind = "no driver"
    private let buffer: JitterBuffer
    private let queue = DispatchQueue(label: "org.remotemic.tap", qos: .userInteractive)
    private let log = Logger(subsystem: "org.remotemic.helper", category: "tap")
    private var tap = AudioObjectID(kAudioObjectUnknown)
    private var device = AudioDeviceID(kAudioObjectUnknown)
    private var output = AudioDeviceID(kAudioObjectUnknown)
    private var proc: AudioDeviceIOProcID?
    private var playing = false

    init(buffer: JitterBuffer) {
        self.buffer = buffer
    }

    var ready: Bool { device != kAudioObjectUnknown && AudioFeed.find(uid: Self.uid) == device }

    var inUse: Bool { AudioFeed.running(AudioFeed.find(uid: Self.uid)) }

    private static func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                   mElement: kAudioObjectPropertyElementMain)
    }

    private static func defaultOutput() -> AudioDeviceID {
        var a = address(kAudioHardwarePropertyDefaultOutputDevice)
        var id = AudioDeviceID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        return AudioObjectGetPropertyData(system, &a, 0, nil, &size, &id) == noErr ? id : AudioDeviceID(0)
    }

    /// Removes a device and tap of ours that an earlier run left behind.
    func cleanUp() {
        let old = AudioFeed.find(uid: Self.uid)
        if old != kAudioObjectUnknown {
            log.info("removing a leftover device: \(AudioHardwareDestroyAggregateDevice(old))")
        }
        var a = Self.address(kAudioHardwarePropertyTapList)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(Self.system, &a, 0, nil, &size) == noErr, size > 0 else { return }
        var taps = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(Self.system, &a, 0, nil, &size, &taps) == noErr else { return }
        for id in taps {
            var d = Self.address(kAudioTapPropertyDescription)
            var value: Unmanaged<CATapDescription>?
            var n = UInt32(MemoryLayout<Unmanaged<CATapDescription>?>.size)
            guard AudioObjectGetPropertyData(id, &d, 0, nil, &n, &value) == noErr,
                  value?.takeRetainedValue().name == Self.tapName
            else { continue }
            log.info("removing a leftover tap: \(AudioHardwareDestroyProcessTap(id))")
        }
    }

    /// The IOProc that plays our audio on the default output (muted by the tap). Made again if the default changed.
    private func openOutput() -> Bool {
        let found = Self.defaultOutput()
        if proc != nil && found == output { return true }
        closeOutput()
        guard found != kAudioObjectUnknown else { return false }
        var a = Self.address(kAudioDevicePropertyNominalSampleRate)
        var rate = Float64(Proto.sampleRate)
        var size = UInt32(MemoryLayout<Float64>.size)
        AudioObjectGetPropertyData(found, &a, 0, nil, &size, &rate)
        let step = rate > 0 ? Proto.sampleRate / rate : 1
        let buffer = self.buffer
        var mono = [Float](repeating: 0, count: 8192)
        var newProc: AudioDeviceIOProcID?
        let status = AudioDeviceCreateIOProcIDWithBlock(&newProc, found, queue) { _, _, _, out, _ in
            // The same signal on every channel of every stream; the tap mixes it back to mono.
            let list = UnsafeMutableAudioBufferListPointer(out)
            guard let first = list.first, first.mNumberChannels > 0 else { return }
            let frames = min(mono.count, Int(first.mDataByteSize) / (MemoryLayout<Float>.size
                                                                       * Int(first.mNumberChannels)))
            mono.withUnsafeMutableBufferPointer { buffer.render(into: $0.baseAddress!, count: frames, step: step) }
            for stream in list {
                guard let data = stream.mData?.assumingMemoryBound(to: Float.self) else { continue }
                let channels = Int(stream.mNumberChannels)
                let n = min(frames, Int(stream.mDataByteSize) / (MemoryLayout<Float>.size * max(channels, 1)))
                for f in 0..<n {
                    for c in 0..<channels { data[f * channels + c] = mono[f] }
                }
            }
        }
        guard status == noErr, let newProc else {
            log.error("opening the audio output: \(status)")
            return false
        }
        output = found
        proc = newProc
        return true
    }

    private func closeOutput() {
        guard let proc else { return }
        if playing { AudioDeviceStop(output, proc) }
        AudioDeviceDestroyIOProcID(output, proc)
        self.proc = nil
        output = AudioDeviceID(kAudioObjectUnknown)
        playing = false
    }

    /// Makes the tap and the device.
    private func publish() {
        if ready { return }
        stop()
        cleanUp()
        // The process has an audio "process object" (what a tap refers to) once it has an IOProc.
        guard openOutput() else {
            log.error("no audio output device: the microphone cannot be made")
            return
        }
        var a = Self.address(kAudioHardwarePropertyTranslatePIDToProcessObject)
        var pid = getpid()
        var process = AudioObjectID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioObjectID>.size)
        var status = AudioObjectGetPropertyData(Self.system, &a, UInt32(MemoryLayout<pid_t>.size), &pid, &size,
                                                &process)
        guard status == noErr, process != kAudioObjectUnknown else {
            log.error("no audio process object: \(status)")
            return
        }
        // Only this process, never another app's sound.
        let description = CATapDescription(monoMixdownOfProcesses: [process])
        description.name = Self.tapName
        description.isPrivate = false
        description.muteBehavior = .muted
        if tap != kAudioObjectUnknown { AudioHardwareDestroyProcessTap(tap) }
        status = AudioHardwareCreateProcessTap(description, &tap)
        guard status == noErr else {
            log.error("making the audio tap: \(status)")
            tap = AudioObjectID(kAudioObjectUnknown)
            return
        }
        let composition: [String: Any] = [
            kAudioAggregateDeviceNameKey: Self.name,
            kAudioAggregateDeviceUIDKey: Self.uid,
            kAudioAggregateDeviceIsPrivateKey: 0,
            kAudioAggregateDeviceTapListKey: [
                [kAudioSubTapUIDKey: description.uuid.uuidString, kAudioSubTapDriftCompensationKey: 1]
            ],
        ]
        status = AudioHardwareCreateAggregateDevice(composition as CFDictionary, &device)
        guard status == noErr else {
            log.error("making the microphone device: \(status)")
            device = AudioDeviceID(kAudioObjectUnknown)
            return
        }
        log.info("virtual microphone published (no driver)")
    }

    func start() {
        // Also again after an audio server restart, or when the default output changed.
        if !ready { publish() }
        guard ready, openOutput(), let proc, !playing else { return }
        let status = AudioDeviceStart(output, proc)
        if status == noErr {
            playing = true
        } else {
            log.error("starting the audio output: \(status)")
        }
    }

    func stop() {
        closeOutput()
        if device != kAudioObjectUnknown {
            AudioHardwareDestroyAggregateDevice(device)
            log.info("virtual microphone removed")
        }
        if tap != kAudioObjectUnknown { AudioHardwareDestroyProcessTap(tap) }
        device = AudioDeviceID(kAudioObjectUnknown)
        tap = AudioObjectID(kAudioObjectUnknown)
    }
}
