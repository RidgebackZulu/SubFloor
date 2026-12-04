import Testing
import Foundation
import DSPCore
@testable import Modems

/// Keyed CW at 12 kHz: `leadIn` s of silence, the text, then 1.5 s of silence. Key-down power is
/// `amplitude²/2`, which the SNR helper needs as `signalPower` (ruling R7).
private func cwAudio(_ text: String, wpm: Double, hz: Double, amplitude: Float = 0.5, leadIn: Double = 1.0,
                     rate: Double = 12_000) -> [Float] {
    let unit = Int(MorseCode.dotSeconds(wpm: wpm) * rate)
    var keyed = [Bool](repeating: false, count: Int(leadIn * rate))
    for e in MorseCode.timeline(for: text) { keyed += Array(repeating: e.on, count: e.units * unit) }
    keyed += [Bool](repeating: false, count: Int(1.5 * rate))
    return keyed.enumerated().map { i, on in
        on ? amplitude * Float(sin(2 * Double.pi * hz * Double(i) / rate)) : 0
    }
}

private func run(_ decoder: any SignalDecoder, _ audio: [Float], chunk: Int = 1_024) -> String {
    var text = ""
    for start in stride(from: 0, to: audio.count, by: chunk) {
        audio[start..<min(start + chunk, audio.count)].withUnsafeBufferPointer { text += decoder.process($0) }
    }
    return text
}

private func clean(_ s: String) -> String {
    s.split(separator: " ").joined(separator: " ")
}

/// R9/R10: -8 dB is at the detection limit, so the target is a mean over seeds, and the seeds are
/// held out: parameters were tuned on seeds 1...80 only, never on 1001...1040.
@Test func decodesAtMinus8dB() {
    let sent = "CQ TEST DE W1AW K"
    let clear = cwAudio(sent, wpm: 20, hz: 800)
    var total = 0.0
    for seed in 1001...1040 {
        let audio = ModemTestSignals.awgn(clear, snrDb: -8, seed: UInt64(seed), signalPower: 0.5 * 0.5 / 2)
        let text = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio))
        total += ModemTestSignals.characterAccuracy(sent: sent, received: text)
    }
    #expect(total / 40 >= 0.95)
}

@Test(arguments: [8.0, 12.0, 35.0, 40.0])
func decodesAcrossSpeedsAtPlus10dB(_ wpm: Double) {
    let sent = "CQ TEST DE W1AW K"
    let audio = ModemTestSignals.awgn(cwAudio(sent, wpm: wpm, hz: 800), snrDb: 10, seed: 11, signalPower: 0.5 * 0.5 / 2)
    let text = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio))
    #expect(ModemTestSignals.characterAccuracy(sent: sent, received: text) >= 0.95, "got '\(text)'")
}

@Test func recoversAfterLongCarrier() {
    let sent = "CQ TEST DE W1AW K"
    let carrier = [Float](repeating: 0, count: 12_000) + ModemTestSignals.tone(800, seconds: 3, amplitude: 0.5)
    let audio = ModemTestSignals.awgn(carrier + cwAudio(sent, wpm: 20, hz: 800, leadIn: 0.5), snrDb: 10, seed: 12,
                                      signalPower: 0.5 * 0.5 / 2)
    let text = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio))
    #expect(ModemTestSignals.characterAccuracy(sent: sent, received: text) >= 0.95, "got '\(text)'")
}

@Test func followsSpeedChange() {
    let first = "CQ TEST DE W1AW K", second = "PARIS PARIS 73"
    let a = ModemTestSignals.awgn(cwAudio(first, wpm: 20, hz: 800), snrDb: 10, seed: 13, signalPower: 0.5 * 0.5 / 2)
    let b = ModemTestSignals.awgn(cwAudio(second, wpm: 30, hz: 800, leadIn: 0.3), snrDb: 10, seed: 14, signalPower: 0.5 * 0.5 / 2)
    let decoder = CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000)
    let textA = clean(run(decoder, a))
    let textB = clean(run(decoder, b))
    #expect(ModemTestSignals.characterAccuracy(sent: first, received: textA) >= 0.95, "got '\(textA)'")
    #expect(ModemTestSignals.characterAccuracy(sent: second, received: textB) >= 0.95, "got '\(textB)'")
}

@Test func twoSignals150HzApartDecodeIndependently() {
    let a = cwAudio("PARIS PARIS", wpm: 18, hz: 700)
    let b = cwAudio("TEST TEST", wpm: 25, hz: 850)
    var mixed = [Float](repeating: 0, count: max(a.count, b.count))
    for i in 0..<a.count { mixed[i] += a[i] }
    for i in 0..<b.count { mixed[i] += b[i] }
    let audio = ModemTestSignals.awgn(mixed, snrDb: 10, seed: 2, signalPower: 0.5 * 0.5 / 2)
    let ta = clean(run(CWModem.makeDecoder(frequencyHz: 700, sampleRate: 12_000), audio))
    let tb = clean(run(CWModem.makeDecoder(frequencyHz: 850, sampleRate: 12_000), audio))
    #expect(ModemTestSignals.characterAccuracy(sent: "PARIS PARIS", received: ta) >= 0.95)
    #expect(ModemTestSignals.characterAccuracy(sent: "TEST TEST", received: tb) >= 0.95)
    #expect(!ta.contains("TEST"))
    #expect(!tb.contains("PARIS"))
}

@Test func noiseOnlyNoText() {
    // Spaces count too: an idle decoder must stay silent, not stream word gaps.
    let audio = ModemTestSignals.noise(seconds: 60, seed: 3)
    let text = run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio)
    #expect(text.isEmpty, "got \(text.count) characters")
    // Strong noise (sigma 0.5) may rarely let a blip through, but never a stream.
    let loud = run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), ModemTestSignals.noise(seconds: 60, sigma: 0.5, seed: 105))
    #expect(loud.count <= 4, "got \(loud.count) characters")
}

/// Results of parallel jobs, filled under a lock.
private final class ResultBox<T>: @unchecked Sendable {
    var items: [T?]
    let lock = NSLock()
    init(_ n: Int) { items = Array(repeating: nil, count: n) }
}

/// Runs `count` independent jobs on all cores and returns their results in order.
private func parallel<T>(_ count: Int, _ job: @Sendable (Int) -> T) -> [T] {
    let box = ResultBox<T>(count)
    DispatchQueue.concurrentPerform(iterations: count) { i in
        let r = job(i)
        box.lock.lock(); box.items[i] = r; box.lock.unlock()
    }
    return box.items.map { $0! }
}

/// The end of a strong transmission is not followed by a stray dot (or dash) read from the noise:
/// the engine's parallel-decode CW signal (+15 dB, 3000 Hz) with 12 s of noise after it, on held-out
/// seeds. The tracked peak used to decay from the signal's level through the noise for about 10 s
/// with the gate open, and about one run in ten ended "... DX E".
@Test func noStrayElementAfterTransmission() {
    let sent = "TEST DE OH2XX OH2XX PSE K 73 GL ES DX"
    let clear = cwAudio(sent, wpm: 20, hz: 3_000) + [Float](repeating: 0, count: 12 * 12_000)
    let texts = parallel(40) { i in
        let audio = ModemTestSignals.awgn(clear, snrDb: 15, seed: UInt64(3001 + i), signalPower: 0.5 * 0.5 / 2)
        return clean(run(CWModem.makeDecoder(frequencyHz: 3_000, sampleRate: 12_000), audio))
    }
    for (i, text) in texts.enumerated() {
        #expect(text.hasSuffix("ES DX"), "seed \(3001 + i): '\(text)'")
        #expect(ModemTestSignals.characterAccuracy(sent: sent, received: text) >= 0.95, "seed \(3001 + i): '\(text)'")
    }
}

@Test func reportsSubmodeAndRegisters() {
    let decoder = CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000)
    let audio = cwAudio("CQ TEST DE W1AW K", wpm: 25, hz: 800)
    _ = run(decoder, audio)
    #expect(decoder.submode == "CW 25WPM" || decoder.submode == "CW 24WPM" || decoder.submode == "CW 26WPM")
    #expect(decoder.constellation().isEmpty)
    // Compared outside #expect: reflecting an optional metatype crashes swift-testing on Linux.
    let found = ModemCatalog.streaming(.cw) != nil
    #expect(found)
}

@Test func afcPullsTowardTrueFrequency() {
    let clear = cwAudio("CQ CQ CQ DE W1AW W1AW K CQ CQ CQ DE W1AW K", wpm: 20, hz: 806)
    let audio = ModemTestSignals.awgn(clear, snrDb: 10, seed: 4, signalPower: 0.5 * 0.5 / 2)
    let decoder = CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000)
    let text = clean(run(decoder, audio))
    #expect(abs(decoder.frequencyHz - 806) < 2)
    #expect(ModemTestSignals.characterAccuracy(sent: "CQ CQ CQ DE W1AW W1AW K CQ CQ CQ DE W1AW K", received: text) >= 0.95)
}

@Test func resetRestoresFrequency() {
    let decoder = CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000)
    _ = run(decoder, cwAudio("CQ CQ CQ DE W1AW K", wpm: 20, hz: 806))
    decoder.reset()
    #expect(decoder.frequencyHz == 800)
}

@Test func coreDecodesPerBlockEnvelope() {
    // Clean 5 ms magnitude blocks: noise floor 0.01 with a 0.5 tone, "CQ TEST" at 20 WPM.
    let blockMs = 5.0
    let blocksPerDot = Int((MorseCode.dotSeconds(wpm: 20) * 1_000 / blockMs).rounded())
    var env = [Float](repeating: 0.01, count: 200)
    for e in MorseCode.timeline(for: "CQ TEST") {
        env += [Float](repeating: e.on ? 0.5 : 0.01, count: e.units * blocksPerDot)
    }
    env += [Float](repeating: 0.01, count: 400)
    let core = CWDecoderCore(sampleRate: 1_000, pitchHz: 800)
    let text = env.withUnsafeBufferPointer { core.process(envelope: $0, blockMs: blockMs) }
    #expect(text.trimmingCharacters(in: .whitespaces) == "CQ TEST")
}

@Test func decodedTextDoesNotDependOnChunking() {
    let sent = "CQ TEST DE W1AW K"
    let audio = ModemTestSignals.awgn(cwAudio(sent, wpm: 20, hz: 800), snrDb: 0, seed: 7, signalPower: 0.5 * 0.5 / 2)
    let a = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio, chunk: 1_024))
    let b = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio, chunk: 333))
    #expect(a == sent)
    #expect(b == sent)
}

@Test func speedClusterFindsTheDot() {
    // "C" then a word gap, in ms at 20 WPM, with jitter and one carrier-length outlier.
    let runs: [Double] = [185, 55, 62, 58, 181, 66, 59, 175, 420, 64, 57, 190, 60, 1_200]
    let dot = CWEnvelopeDecoder.shortCluster(of: runs)
    #expect(dot != nil)
    #expect(abs((dot ?? 0) - 60) < 8)
    // All runs alike: no short/long structure, so no estimate.
    #expect(CWEnvelopeDecoder.shortCluster(of: [60, 62, 58, 61, 59, 63, 60, 62]) == nil)
    // Too few runs to cluster: no estimate, and no crash.
    #expect(CWEnvelopeDecoder.shortCluster(of: []) == nil)
    #expect(CWEnvelopeDecoder.shortCluster(of: [60, 180, 60]) == nil)
}

/// Words made of 1 and 3 unit elements only: a speed estimate that takes the 3-unit runs for dots
/// reads this as "IIIITTEE...". The lead-in gap must not count as a keying gap.
@Test(arguments: [1.0, 1.2])
func shortElementsAfterLeadInKeepTheSpeed(_ leadIn: Double) {
    let sent = "EE TT EE EE TT EE TEST TEST"
    let audio = ModemTestSignals.awgn(cwAudio(sent, wpm: 20, hz: 800, leadIn: leadIn), snrDb: 10, seed: 21,
                                      signalPower: 0.5 * 0.5 / 2)
    let text = clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio))
    #expect(ModemTestSignals.characterAccuracy(sent: sent, received: text) >= 0.95, "got '\(text)'")
}

@Test func fastKeyingAtLowSNRDecodesFromTheFirstCharacter() {
    var total = 0.0
    for seed in 1...5 {
        let audio = ModemTestSignals.awgn(cwAudio("CQ TEST DE W1AW K", wpm: 35, hz: 800), snrDb: 0, seed: UInt64(seed),
                                          signalPower: 0.5 * 0.5 / 2)
        total += ModemTestSignals.characterAccuracy(sent: "CQ TEST DE W1AW K",
                                                    received: clean(run(CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000), audio)))
    }
    #expect(total / 5 >= 0.95)
}

/// The AFC must be unambiguous over the whole CW lock range (25 Hz), not only the first 16.7 Hz.
@Test(arguments: [(20.0, 20.0), (-20.0, 20.0), (25.0, 20.0), (-25.0, 20.0), (20.0, 30.0)])
func afcPullsInFromTheEdgeOfTheLockRange(_ offsetHz: Double, _ wpm: Double) {
    let sent = "CQ CQ CQ DE W1AW W1AW K CQ CQ CQ DE W1AW W1AW K"
    let signal = 800 + offsetHz
    let audio = ModemTestSignals.awgn(cwAudio(sent, wpm: wpm, hz: signal), snrDb: 10, seed: 31, signalPower: 0.5 * 0.5 / 2)
    let decoder = CWModem.makeDecoder(frequencyHz: 800, sampleRate: 12_000)
    let text = clean(run(decoder, audio))
    #expect(ModemTestSignals.characterAccuracy(sent: sent, received: text) >= 0.95, "got '\(text)'")
    #expect(abs(decoder.frequencyHz - signal) <= 2, "tuned to \(decoder.frequencyHz), signal at \(signal)")
}
