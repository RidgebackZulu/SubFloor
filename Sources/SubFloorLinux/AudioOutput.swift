import CPulse
import DSPCore
import Foundation
import Synchronization

/// Linux speaker output: 48 kHz mono float to PulseAudio, which PipeWire (Omarchy's sound server)
/// serves through pipewire-pulse. The same interface and ring discipline as the macOS `AudioOutput`
/// (AVAudioEngine): the DSP thread pushes into an SPSC ring, and a playback thread drains it in 10 ms
/// blocks into `pa_simple_write`, which blocks and so paces it. It re-primes to ~50 ms after an
/// underrun, and plays silence rather than stopping the stream.
final class AudioOutput: @unchecked Sendable {
    static let sampleRate = 48_000.0
    static let targetLatency = 2_400
    static let blockFrames = 480
    /// Under `swift test` nothing reaches the speakers: the engines still run, at no volume.
    static let speakersSilenced = ProcessInfo.processInfo.processName.contains("xctest")
        || ProcessInfo.processInfo.environment["SUBFLOOR_MUTE"] != nil

    let underruns = Atomic<Int>(0)
    private let ring = SPSCRing<Float>(capacity: 48_000, fill: 0)
    private let primed = Atomic<Bool>(false)
    private let running = Atomic<Bool>(false)
    private let lifecycle = NSLock()
    private var thread: Thread?
    private var exited: DispatchSemaphore?
    /// Called (on the playback thread) when the sound server cannot be reached.
    var onError: (@Sendable (String) -> Void)?

    /// DSP thread. Drops a block when the buffer is already 4× the latency target, bounding drift.
    func push(_ samples: UnsafeBufferPointer<Float>) {
        guard ring.availableToRead < Self.targetLatency * 4 else { return }
        ring.write(samples)
    }

    func start() throws {
        lifecycle.lock()
        defer { lifecycle.unlock() }
        guard !running.load(ordering: .acquiring) else { return }
        running.store(true, ordering: .releasing)
        let done = DispatchSemaphore(value: 0)
        exited = done
        let t = Thread { [unowned self] in
            play()
            done.signal()
        }
        t.name = "SubFloor audio"
        t.qualityOfService = .userInteractive
        thread = t
        t.start()
    }

    func stop() {
        lifecycle.lock()
        defer { lifecycle.unlock() }
        if running.exchange(false, ordering: .acquiringAndReleasing) { exited?.wait() }
        exited = nil
        thread = nil
        ring.drain()
        primed.store(false, ordering: .releasing)
    }

    private func render(_ out: UnsafeMutableBufferPointer<Float>) {
        if !primed.load(ordering: .acquiring) {
            guard ring.availableToRead >= max(Self.targetLatency, out.count) else {
                out.update(repeating: 0)
                return
            }
            primed.store(true, ordering: .releasing)
        }
        let n = ring.read(into: out)
        if n < out.count {
            UnsafeMutableBufferPointer(rebasing: out[n...]).update(repeating: 0)
            underruns.add(1, ordering: .relaxed)
            primed.store(false, ordering: .releasing)
        }
    }

    /// Playback thread: opens the stream (retrying every 2 s while the sound server is away) and
    /// writes a block at a time until `stop`.
    private func play() {
        var block = [Float](repeating: 0, count: Self.blockFrames)
        var stream: OpaquePointer?
        var reported = false
        defer { sf_pulse_close(stream) }
        while running.load(ordering: .acquiring) {
            if stream == nil {
                if Self.speakersSilenced {
                    // Drain at the real rate so the ring behaves as it would with speakers.
                    block.withUnsafeMutableBufferPointer { render($0) }
                    Thread.sleep(forTimeInterval: Double(Self.blockFrames) / Self.sampleRate)
                    continue
                }
                var error = [CChar](repeating: 0, count: 256)
                stream = sf_pulse_open("SubFloor", "Receiver", UInt32(Self.sampleRate), 40, &error, error.count)
                if stream == nil {
                    if !reported {
                        onError?(String(decoding: error.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self))
                        reported = true
                    }
                    ring.drain()
                    Thread.sleep(forTimeInterval: 2)
                    continue
                }
                reported = false
            }
            block.withUnsafeMutableBufferPointer { render($0) }
            if let s = stream, block.withUnsafeBufferPointer({ sf_pulse_write(s, $0.baseAddress!, $0.count) }) != 0 {
                sf_pulse_close(s)
                stream = nil
            }
        }
    }
}
