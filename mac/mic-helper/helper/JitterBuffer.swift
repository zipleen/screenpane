// SPDX-License-Identifier: AGPL-3.0-or-later
// Between the network and the audio device: frames arrive late, early, out of order or not at all, and the
// sender's clock is not the Mac's clock. The buffer keeps a small amount of audio waiting, plays a frame that
// did not come as a quieter copy of the one before it, and plays a little faster or slower to stay at its target.

import Foundation
import os

final class JitterBuffer: @unchecked Sendable {
    private static let capacityFrames = 100  // 1 s
    private static let capacity = capacityFrames * Proto.frameSamples
    static let minTarget = 40 * 48  // samples
    static let maxTarget = 120 * 48
    /// More than the target plus this: skip ahead.
    static let maxExcess = 150 * 48
    /// Playback speed stays within this of 1.
    static let maxRateChange = 0.005

    private struct State {
        var samples = [Float](repeating: 0, count: JitterBuffer.capacity)
        var slots = [Int64](repeating: -1, count: JitterBuffer.capacityFrames)  // the frame number in each slot
        var started = false
        var priming = true
        var playPos = 0.0  // samples
        var newestEnd: Int64 = 0  // samples
        var target = JitterBuffer.minTarget
        var smoothedFill = Double(JitterBuffer.minTarget)
        var calm = 0  // samples played since the last underrun or the last step down
        var raised = false  // the target went up in this second
        var underruns = 0
        var late = 0
        var concealed = 0
        var skipped = 0
        var lastArrival: UInt64 = 0  // uptime, ns
        var longestGapMs = 0  // between two frames' arrivals, this session
    }

    private let state = OSAllocatedUnfairLock(initialState: State())

    func reset() {
        state.withLock { $0 = State() }
    }

    /// A frame of `Proto.frameSamples` samples (16-bit little-endian) with its sequence number.
    func push(seq: UInt64, pcm: Data) {
        guard pcm.count == Proto.audioBytes, seq < UInt64(Int64.max) / UInt64(Proto.frameSamples) else { return }
        var floats = [Float](repeating: 0, count: Proto.frameSamples)
        pcm.withUnsafeBytes { raw in
            for i in 0..<Proto.frameSamples {
                floats[i] = Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: i * 2, as: Int16.self))) / 32768
            }
        }
        let frame = Int64(seq)
        let pos = frame * Int64(Proto.frameSamples)
        let end = pos + Int64(Proto.frameSamples)
        let input = floats
        let now = DispatchTime.now().uptimeNanoseconds
        state.withLock { s in
            if s.lastArrival != 0 { s.longestGapMs = max(s.longestGapMs, Int((now - s.lastArrival) / 1_000_000)) }
            s.lastArrival = now
            // The first frame, or a jump in time (the sender paused): start again from here.
            if !s.started || abs(end - s.newestEnd) > Int64(Self.capacity / 2) {
                s.started = true
                s.priming = true
                s.playPos = Double(pos)
                s.newestEnd = end
                s.slots = [Int64](repeating: -1, count: Self.capacityFrames)
                s.smoothedFill = Double(s.target)
            } else if Double(end) <= s.playPos {
                s.late += 1
                return
            }
            let slot = Int(frame % Int64(Self.capacityFrames))
            let base = slot * Proto.frameSamples
            for i in 0..<Proto.frameSamples { s.samples[base + i] = input[i] }
            s.slots[slot] = frame
            s.newestEnd = max(s.newestEnd, end)
        }
    }

    private static func sample(_ s: State, _ pos: Int64) -> (Float, concealed: Bool) {
        let n = Int64(Proto.frameSamples)
        for back in Int64(0)...2 {
            let p = pos - back * n
            if p < 0 { break }
            let frame = p / n
            let slot = Int(frame % Int64(capacityFrames))
            if s.slots[slot] == frame {
                // A missing frame is the one before it, quieter each time.
                let gain: Float = back == 0 ? 1 : back == 1 ? 0.5 : 0.25
                return (s.samples[slot * Proto.frameSamples + Int(p % n)] * gain, back != 0)
            }
        }
        return (0, true)
    }

    /// The next `count` samples to play. `step`: the device's samples are this many of ours apart (48000 / its
    /// sample rate).
    func render(into out: UnsafeMutablePointer<Float>, count: Int, step: Double = 1) {
        state.withLockUnchecked { s in
            var i = 0
            defer {
                while i < count {
                    out[i] = 0
                    i += 1
                }
            }
            guard s.started else { return }
            var fill = Double(s.newestEnd) - s.playPos
            if s.priming {
                if fill < Double(s.target) { return }
                s.priming = false
                // What piled up before playing started (the device was being made) is not played late.
                if fill > Double(s.target + Proto.frameSamples) {
                    s.playPos = Double(s.newestEnd) - Double(s.target)
                    fill = Double(s.target)
                }
                s.smoothedFill = fill
            }
            if fill > Double(s.target + Self.maxExcess) {
                s.skipped += 1
                s.playPos = Double(s.newestEnd) - Double(s.target)
                fill = Double(s.target)
                s.smoothedFill = fill
            }
            // About 2 s to follow the fill level.
            s.smoothedFill += (fill - s.smoothedFill) * min(1, Double(count) * step / 96000)
            // 10 ms away from the target changes the speed by 0.1%.
            let change = (s.smoothedFill - Double(s.target)) / 480 * 0.001
            let rate = step * (1 + max(-Self.maxRateChange, min(Self.maxRateChange, change)))
            var wasConcealed = false
            while i < count {
                let at = Int64(s.playPos)
                if at + 1 >= s.newestEnd {
                    // Nothing left: wait for the target amount again, and keep a bit more from now on.
                    s.underruns += 1
                    s.priming = true
                    // A stall often gives several underruns at once: one step up for all of them.
                    if !s.raised { s.target = min(s.target + 480, Self.maxTarget) }
                    s.raised = true
                    s.calm = 0
                    return
                }
                let frac = Float(s.playPos - Double(at))
                let a = Self.sample(s, at)
                let b = Self.sample(s, at + 1)
                wasConcealed = wasConcealed || a.concealed
                out[i] = a.0 + (b.0 - a.0) * frac
                s.playPos += rate
                i += 1
            }
            if wasConcealed { s.concealed += 1 }
            s.calm += Int(Double(count) * step)
            if s.calm > 48000 { s.raised = false }
            if s.calm > 10 * 48000 {
                s.calm = 48000
                s.target = max(s.target - 240, Self.minTarget)
            }
        }
    }

    struct Stats {
        var bufferedMs: Int
        var targetMs: Int
        var underruns: Int
        var late: Int
        var concealed: Int
        var skipped: Int
        var longestGapMs: Int
    }

    func stats() -> Stats {
        state.withLock { s in
            let fill = s.started ? max(0, Double(s.newestEnd) - s.playPos) : 0
            return Stats(bufferedMs: Int(fill / 48), targetMs: s.target / 48, underruns: s.underruns, late: s.late,
                         concealed: s.concealed, skipped: s.skipped, longestGapMs: s.longestGapMs)
        }
    }
}
