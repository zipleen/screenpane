// SPDX-License-Identifier: AGPL-3.0-or-later
// Lists the Mac's audio devices, or records the virtual microphone and says what it heard.
//   record-mic list
//   record-mic [seconds] [file.wav]
// macOS asks for microphone permission for the terminal app that runs it; without it the recording is silent.

import AVFoundation
import CoreAudio
import Foundation

let system = AudioObjectID(kAudioObjectSystemObject)

func address(_ s: AudioObjectPropertySelector, _ scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal)
    -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress(mSelector: s, mScope: scope, mElement: kAudioObjectPropertyElementMain)
}

func string(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) -> String {
    var a = address(selector)
    var value: Unmanaged<CFString>?
    var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
    guard AudioObjectGetPropertyData(object, &a, 0, nil, &size, &value) == noErr, let value else { return "?" }
    return value.takeRetainedValue() as String
}

func streams(_ device: AudioObjectID, _ scope: AudioObjectPropertyScope) -> Int {
    var a = address(kAudioDevicePropertyStreams, scope)
    var size: UInt32 = 0
    AudioObjectGetPropertyDataSize(device, &a, 0, nil, &size)
    return Int(size) / MemoryLayout<AudioStreamID>.size
}

func devices() -> [AudioDeviceID] {
    var a = address(kAudioHardwarePropertyDevices)
    var size: UInt32 = 0
    AudioObjectGetPropertyDataSize(system, &a, 0, nil, &size)
    var ids = [AudioDeviceID](repeating: 0, count: Int(size) / MemoryLayout<AudioDeviceID>.size)
    AudioObjectGetPropertyData(system, &a, 0, nil, &size, &ids)
    return ids
}

func find(uid: String) -> AudioDeviceID {
    var a = address(kAudioHardwarePropertyTranslateUIDToDevice)
    var cf = uid as CFString
    var device = AudioDeviceID(kAudioObjectUnknown)
    var size = UInt32(MemoryLayout<AudioDeviceID>.size)
    _ = withUnsafeMutablePointer(to: &cf) {
        AudioObjectGetPropertyData(system, &a, UInt32(MemoryLayout<CFString>.size), $0, &size, &device)
    }
    return device
}

let arguments = Array(CommandLine.arguments.dropFirst())
if arguments.first == "list" {
    for d in devices() {
        print("\(string(d, kAudioObjectPropertyName)) [\(string(d, kAudioDevicePropertyDeviceUID))] "
            + "inputs \(streams(d, kAudioObjectPropertyScopeInput)) "
            + "outputs \(streams(d, kAudioObjectPropertyScopeOutput))")
    }
    let feed = find(uid: "RemoteMic:Feed")
    print("hidden feed device: \(feed == kAudioObjectUnknown ? "not there" : string(feed, kAudioObjectPropertyName))")
    exit(0)
}

let seconds = arguments.first.flatMap(Double.init) ?? 5
// The driver's microphone, else the helper's own (no driver).
var mic = find(uid: "RemoteMic:Mic")
if mic == kAudioObjectUnknown { mic = find(uid: "org.remotemic.tapmic") }
guard mic != kAudioObjectUnknown else {
    print("the Remote Microphone does not exist (is the helper running?)")
    exit(1)
}
print("recording \(string(mic, kAudioObjectPropertyName)) [\(string(mic, kAudioDevicePropertyDeviceUID))]")
if AVCaptureDevice.authorizationStatus(for: .audio) == .notDetermined {
    let done = DispatchSemaphore(value: 0)
    AVCaptureDevice.requestAccess(for: .audio) { _ in done.signal() }
    done.wait()
}
print("microphone permission: \(AVCaptureDevice.authorizationStatus(for: .audio) == .authorized ? "yes" : "NO")")

let queue = DispatchQueue(label: "record")
var samples: [Float] = []
var proc: AudioDeviceIOProcID?
var status = AudioDeviceCreateIOProcIDWithBlock(&proc, mic, queue) { _, input, _, _, _ in
    for buffer in UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: input)) {
        guard let data = buffer.mData else { continue }
        let n = Int(buffer.mDataByteSize) / MemoryLayout<Float>.size
        samples.append(contentsOf: UnsafeBufferPointer(start: data.assumingMemoryBound(to: Float.self), count: n))
    }
}
guard status == noErr, let proc else {
    print("cannot open the microphone: \(status)")
    exit(1)
}
status = AudioDeviceStart(mic, proc)
guard status == noErr else {
    print("cannot record: \(status)")
    exit(1)
}
Thread.sleep(forTimeInterval: seconds)
AudioDeviceStop(mic, proc)
AudioDeviceDestroyIOProcID(mic, proc)

queue.sync {
    // Level and pitch of the parts with sound (10 ms blocks above -60 dB).
    var squares = 0.0
    var sounding = 0
    var crossings = 0
    var last: Float = 0
    var peak: Float = 0
    for start in stride(from: 0, to: samples.count - 479, by: 480) {
        let block = samples[start..<start + 480]
        let power = block.reduce(0.0) { $0 + Double($1 * $1) }
        guard (power / 480).squareRoot() > 0.001 else { continue }
        for v in block {
            if v >= 0 && last < 0 { crossings += 1 }
            last = v
            peak = max(peak, abs(v))
        }
        squares += power
        sounding += 480
    }
    print(String(format: "recorded %.2f s", Double(samples.count) / 48000))
    if sounding == 0 {
        print("silence")
    } else {
        let s = Double(sounding) / 48000
        print(String(format: "sound in %.2f s: level %.4f rms, peak %.3f, about %.0f zero crossings per second", s,
                     (squares / Double(sounding)).squareRoot(), peak, Double(crossings) / s))
    }
    if arguments.count > 1 {
        let url = URL(fileURLWithPath: arguments[1])
        let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1)!
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(max(samples.count, 1))),
              let file = try? AVAudioFile(forWriting: url, settings: [
                  AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 48000, AVNumberOfChannelsKey: 1,
                  AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false])
        else {
            print("cannot write \(url.path)")
            return
        }
        buffer.frameLength = AVAudioFrameCount(samples.count)
        for (i, v) in samples.enumerated() { buffer.floatChannelData![0][i] = v }
        do {
            try file.write(from: buffer)
            print("written to \(url.path)")
        } catch {
            print("writing \(url.path): \(error)")
        }
    }
}
