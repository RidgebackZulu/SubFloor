import DSPCore
import Foundation
import Modems
import Recording
import SubFloorCore
import Synchronization
#if SUBFLOOR_SDRPLAY
import SDRplayKit
#endif

/// The Linux app's model: the same `DSPEngine` the macOS app runs (receiver, spectrum, modems,
/// recorders), driven from the web UI's commands instead of SwiftUI. Every mutation happens under
/// `lock`; `snapshot()` is what the UI sees.
final class Radio: @unchecked Sendable {
    let engine = DSPEngine()
    private let lock = NSLock()

    private(set) var settings: LinuxSettings
    private var source: (any IQSource)?
    private var activeKind: SourceKind = .demo
    private var running = false
    private var modem: ModemControl
    private var decodeLog = DecodeLog()
    private var bookmarks: [Bookmark]
    private let bookmarkStore = BookmarkStore(url: Paths.bookmarks)
    private var notice: (level: String, text: String, at: Date)?
    private var settingsDirty = false
    private var lastSave = Date.distantPast
    #if SUBFLOOR_SDRPLAY
    private var sdrplayDevice: SDRplayDevice?
    #endif

    /// The part of the capture the spectrum stream covers (nil: all of it). Set by the UI's zoom.
    private var view: ClosedRange<Double>?

    /// SDRplay support was compiled in (the API's header was installed at build time).
    static var hasSDRplay: Bool {
        #if SUBFLOOR_SDRPLAY
        true
        #else
        false
        #endif
    }

    init(settings: LinuxSettings) {
        self.settings = settings
        modem = ModemControl(settings: ModemSettings(mode: settings.modemMode, autoDetect: settings.modemAutoDetect))
        let (loaded, result) = bookmarkStore.load()
        bookmarks = loaded
        if result == .recoveredFromCorrupt || result == .corruptNotPreserved {
            notice = ("warning", "Bookmarks file was unreadable; started from the defaults.", Date())
        }
        engine.audio.onError = { [weak self] message in self?.post("error", message) }
    }

    // MARK: Lifecycle

    var isRunning: Bool { lock.withLock { running } }

    /// Opens the chosen source (SDRplay falls back to the demo signal if it cannot be opened) and starts the engine.
    func start() {
        lock.lock()
        defer { lock.unlock() }
        startLocked()
    }

    func stop() {
        lock.lock()
        defer { lock.unlock() }
        stopLocked()
    }

    private func startLocked() {
        stopLocked()
        let opened = openSource()
        source = opened.source
        activeKind = opened.kind
        let rate = opened.source.sampleRate
        if activeKind == .file {
            settings.centerHz = opened.source.centerFrequency
        } else {
            try? opened.source.setCenterFrequency(settings.centerHz)
        }
        clampVFO(span: rate)
        pushRecordingSetup(sampleRate: rate)
        pushRecordingContexts()
        do {
            try engine.start(source: opened.source, receiver: receiverConfig(rate: rate),
                             spectrum: spectrumSettings, volume: settings.volume)
            running = true
            engine.update(captureCenter: settings.centerHz)
            engine.update(noiseReduction: settings.noiseReduction)
            followPassband()
            syncModem()
            pushAutoRecord()
        } catch {
            running = false
            source = nil
            notice = ("error", "Could not start: \(error)", Date())
        }
    }

    private func stopLocked() {
        engine.stop()
        running = false
        source = nil
        #if SUBFLOOR_SDRPLAY
        sdrplayDevice?.close()
        sdrplayDevice = nil
        #endif
        pushAutoRecord()
    }

    private func openSource() -> (source: any IQSource, kind: SourceKind) {
        switch settings.source {
        case .file:
            if let path = settings.iqFilePath {
                do {
                    let file = try IQFileSource(url: URL(fileURLWithPath: path), centerFrequency: settings.iqFileCenterHz)
                    return (file, .file)
                } catch {
                    notice = ("error", "Cannot play \(path): \(error). Using the demo signal.", Date())
                }
            }
            return (demoSource(), .demo)
        case .sdrplay:
            #if SUBFLOOR_SDRPLAY
            do {
                let device = try SDRplayDevice.open()
                try device.apply(sdrplaySettings(device.settings))
                device.onEvent = { [weak self] event in self?.handle(event) }
                sdrplayDevice = device
                return (device, .sdrplay)
            } catch {
                notice = ("warning", "No SDRplay radio (\(error)). Running the demo signal: start the SDRplay service with sudo systemctl start sdrplay.", Date())
                return (demoSource(), .demo)
            }
            #else
            notice = ("info", "This build has no SDRplay support (the SDRplay API was not installed when it was built). Running the demo signal.", Date())
            return (demoSource(), .demo)
            #endif
        case .demo:
            return (demoSource(), .demo)
        }
    }

    private func demoSource() -> SyntheticSource {
        SyntheticSource(sampleRate: 2_000_000, centerFrequency: settings.centerHz)
    }

    #if SUBFLOOR_SDRPLAY
    private func sdrplaySettings(_ base: SDRplaySettings) -> SDRplaySettings {
        var s = base
        let c = settings.sdrplay
        s.lnaState = c.lnaState
        s.ifGainReductionDb = c.ifGainReductionDb
        s.agc = c.hardwareAGC ? .hz50 : .off
        s.biasT = c.biasT
        s.ppm = c.ppm
        return s
    }

    private func handle(_ event: SDRplayEvent) {
        switch event {
        case .overload(let detected) where detected: post("warning", "The radio is overloaded: lower the LNA state or raise the gain reduction.")
        case .deviceRemoved: post("error", "The SDRplay radio was unplugged.")
        case .deviceFailure: post("error", "The SDRplay radio stopped responding.")
        default: break
        }
    }
    #endif

    private func post(_ level: String, _ text: String) {
        lock.withLock { notice = (level, text, Date()) }
    }

    // MARK: Derived

    private var sampleRate: Double { source?.sampleRate ?? 2_000_000 }

    private func receiverConfig(rate: Double) -> Receiver.Config {
        Receiver.Config(inputRate: rate, offsetHz: settings.vfoHz - settings.centerHz, mode: settings.mode,
                        bandwidthHz: settings.bandwidthHz, cwPitchHz: settings.cwPitchHz,
                        squelchDb: settings.squelchEnabled ? settings.squelchDb : nil, agc: settings.agc)
    }

    private var spectrumSettings: SpectrumSettings {
        SpectrumSettings(fftSize: settings.fftSize, window: .blackmanHarris, framesPerSecond: settings.framesPerSecond,
                         averaging: settings.averaging)
    }

    private var passband: ClosedRange<Double> {
        let c = settings.vfoHz + settings.mode.passbandOffset(bandwidth: settings.bandwidthHz)
        return (c - settings.bandwidthHz / 2)...(c + settings.bandwidthHz / 2)
    }

    private var sourceName: String { source?.name ?? "Stopped" }

    // MARK: Pushes to the engine

    private func pushReceiver() {
        guard running else { return }
        engine.update(receiver: receiverConfig(rate: sampleRate))
        followPassband()
        syncModem()
        pushRecordingContexts()
    }

    private func followPassband() {
        let pb = passband, vfo = settings.vfoHz, usb = settings.mode == .usb
        modem.follow(passband: pb, vfoHz: vfo, upperSideband: usb)
    }

    private func syncModem() {
        guard running else { return }
        modem.sync(engine, captureCenter: settings.centerHz, captureSpan: sampleRate, isFileSource: activeKind == .file)
    }

    private func pushRecordingSetup(sampleRate: Double) {
        let r = settings.recording
        engine.iqRecorder.configure(StreamRecorder.Setup(
            sampleRate: sampleRate, channels: StreamKind.iq.channels, fileFormat: r.iqFormat, sampleFormat: r.iqSampleFormat,
            preRollSeconds: r.preRollSeconds, memoryLimitBytes: r.iqMemoryLimitBytes, folder: r.folder))
        engine.audioRecorder.configure(StreamRecorder.Setup(
            sampleRate: Receiver.audioRate, channels: StreamKind.audio.channels, fileFormat: r.audioFormat, sampleFormat: r.audioSampleFormat,
            preRollSeconds: r.preRollSeconds, holdbackSeconds: AutoRecordTiming.maxHoldbackSeconds,
            ringPreRollSeconds: RecordingSettings.preRollRange.upperBound, memoryLimitBytes: 256 << 20, folder: r.folder))
    }

    private var audioTuning: (hz: Double, mode: String)?

    private func pushRecordingContexts() {
        let hardware = sourceName
        engine.iqRecorder.setContext(RecordingContext(frequencyHz: settings.centerHz, label: "IQ", hardware: hardware))
        engine.audioRecorder.setContext(RecordingContext(frequencyHz: settings.vfoHz, label: settings.mode.label, hardware: hardware))
        if let last = audioTuning, last.hz != settings.vfoHz || last.mode != settings.mode.label { engine.autoRecorder.cut() }
        audioTuning = (settings.vfoHz, settings.mode.label)
    }

    private func pushAutoRecord() {
        let config = AutoRecorder.Config(enabled: settings.autoRecord && running && settings.squelchEnabled && activeKind != .demo,
                                         timing: settings.recording.autoTiming)
        if config != engine.autoRecorder.config { engine.autoRecorder.configure(config) }
    }

    /// Keeps the VFO inside the capture (the edges roll off).
    private func clampVFO(span: Double) {
        let half = span * 0.45
        settings.vfoHz = min(max(settings.vfoHz, settings.centerHz - half), settings.centerHz + half)
    }

    private func changed() { settingsDirty = true }

    // MARK: Commands

    struct CommandError: Error, CustomStringConvertible {
        let description: String
        init(_ d: String) { description = d }
    }

    /// One command from the UI (`{"op": ..., ...}`).
    func perform(_ c: [String: Any]) throws {
        guard let op = c["op"] as? String else { throw CommandError("Missing op") }
        func number(_ key: String) throws -> Double {
            if let d = c[key] as? Double, d.isFinite { return d }
            if let i = c[key] as? Int { return Double(i) }
            throw CommandError("\(op) needs a number '\(key)'")
        }
        func string(_ key: String) throws -> String {
            guard let s = c[key] as? String else { throw CommandError("\(op) needs '\(key)'") }
            return s
        }
        func flag(_ key: String) throws -> Bool {
            guard let b = c[key] as? Bool else { throw CommandError("\(op) needs true or false '\(key)'") }
            return b
        }

        lock.lock()
        defer { lock.unlock() }
        switch op {
        case "start": startLocked()
        case "stop": stopLocked()
        case "toggle": running ? stopLocked() : startLocked()

        case "tune":
            try tuneLocked(number("hz"))
        case "nudge":
            // Steps of the mode's tuning step (or `hz` when given).
            let step = (c["hz"] as? Double) ?? settings.mode.tuningStep
            let steps = try number("steps")
            let target = ((settings.vfoHz + steps * step) / step).rounded() * step
            try tuneLocked(target)
        case "center":
            try centerLocked(number("hz"))
        case "mode":
            guard let mode = DemodMode(rawValue: try string("mode")) else { throw CommandError("Unknown mode") }
            if mode != settings.mode {
                settings.mode = mode
                settings.bandwidthHz = mode.defaultBandwidth
                changed()
                pushReceiver()
                pushAutoRecord()
            }
        case "bandwidth":
            let r = settings.mode.bandwidthRange
            settings.bandwidthHz = min(max(try number("hz"), r.lowerBound), r.upperBound)
            changed(); pushReceiver()
        case "squelch":
            if let on = c["enabled"] as? Bool { settings.squelchEnabled = on }
            if let db = c["db"] as? Double, db.isFinite { settings.squelchDb = Float(min(max(db, -160), 0)) }
            changed(); pushReceiver(); pushAutoRecord()
        case "agc":
            guard let agc = AGCSpeed(rawValue: try string("speed")) else { throw CommandError("Unknown AGC speed") }
            settings.agc = agc
            changed(); pushReceiver()
        case "volume":
            settings.volume = Float(min(max(try number("value"), 0), 1))
            engine.update(volume: settings.volume)
            changed()
        case "nr":
            if let on = c["enabled"] as? Bool { settings.noiseReduction.enabled = on }
            if let s = c["strength"] as? Double, s.isFinite { settings.noiseReduction.strength = min(max(s, 0), 1) }
            engine.update(noiseReduction: settings.noiseReduction)
            changed()
        case "cwPitch":
            settings.cwPitchHz = min(max(try number("hz"), 300), 1_200)
            changed(); pushReceiver()

        case "spectrum":
            if let n = c["fftSize"] as? Int, LinuxSettings.fftSizes.contains(n) { settings.fftSize = n }
            if let f = c["fps"] as? Double, f.isFinite { settings.framesPerSecond = min(max(f, 5), 60) }
            if let a = c["averaging"] as? Double, a.isFinite { settings.averaging = Float(min(max(a, 0), 0.95)) }
            engine.update(spectrum: spectrumSettings)
            changed()
        case "view":
            if let lo = c["startHz"] as? Double, let hi = c["endHz"] as? Double, lo.isFinite, hi.isFinite, hi > lo {
                view = lo...hi
            } else {
                view = nil
            }
        case "resetPeak":
            engine.resetPeak()

        case "source":
            guard let kind = SourceKind(rawValue: try string("kind")) else { throw CommandError("Unknown source") }
            if kind == .file {
                let path = (try string("path") as NSString).expandingTildeInPath
                guard FileManager.default.isReadableFile(atPath: path) else { throw CommandError("Cannot read \(path)") }
                settings.iqFilePath = path
                if let hz = c["centerHz"] as? Double, hz.isFinite, hz > 0 { settings.iqFileCenterHz = hz }
            }
            settings.source = kind
            changed()
            startLocked()
        case "sdrplay":
            if let v = c["lna"] as? Int { settings.sdrplay.lnaState = min(max(v, 0), 9) }
            if let v = c["gr"] as? Int { settings.sdrplay.ifGainReductionDb = min(max(v, 20), 59) }
            if let v = c["agc"] as? Bool { settings.sdrplay.hardwareAGC = v }
            if let v = c["biasT"] as? Bool { settings.sdrplay.biasT = v }
            if let v = c["ppm"] as? Double, v.isFinite { settings.sdrplay.ppm = min(max(v, -100), 100) }
            changed()
            #if SUBFLOOR_SDRPLAY
            if let device = sdrplayDevice {
                do { try device.apply(sdrplaySettings(device.settings)) } catch { notice = ("error", "\(error)", Date()) }
            }
            #endif

        case "record":
            let kinds: [StreamKind]
            switch try string("kind") {
            case "audio": kinds = [.audio]
            case "iq": kinds = [.iq]
            case "both": kinds = [.audio, .iq]
            default: throw CommandError("Unknown recording kind")
            }
            let on = try flag("on")
            for k in kinds { on ? startRecordingLocked(k) : stopRecordingLocked(k) }
        case "autoRecord":
            settings.autoRecord = try flag("on")
            changed(); pushAutoRecord()
            if settings.autoRecord && !settings.squelchEnabled {
                notice = ("info", "Auto-record needs the squelch on.", Date())
            }
        case "recordingFormat":
            if let f = c["audio"] as? String, let format = FileFormat(rawValue: f) { settings.recording.audioFormat = format }
            if let f = c["iq"] as? String, let format = FileFormat(rawValue: f) { settings.recording.iqFormat = format }
            if let p = c["preRoll"] as? Double { settings.recording.preRollSeconds = p }
            settings.recording = settings.recording.normalized()
            changed()
            if running { pushRecordingSetup(sampleRate: sampleRate) }

        case "modem":
            let mode = (c["mode"] as? String).flatMap(ModeID.init(rawValue:))
            modem.setMode(mode)
            settings.modemMode = modem.settings.mode
            changed(); syncModem()
        case "modemAuto":
            modem.setAutoDetect(try flag("on"))
            settings.modemAutoDetect = modem.settings.autoDetect
            changed(); syncModem()
        case "modemClear":
            engine.modemCommand(.resetBox)

        case "bookmarkAdd":
            let name = ((c["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
                ?? Self.formatMHz(settings.vfoHz)
            bookmarks.append(Bookmark(name: name, frequencyHz: settings.vfoHz, mode: settings.mode, bandwidthHz: settings.bandwidthHz,
                                      upconverter: false, group: c["group"] as? String, created: Date()))
            try saveBookmarks()
        case "bookmarkRemove":
            guard let id = UUID(uuidString: try string("id")) else { throw CommandError("Bad bookmark id") }
            bookmarks.removeAll { $0.id == id }
            try saveBookmarks()
        case "bookmarkGo":
            guard let id = UUID(uuidString: try string("id")), let b = bookmarks.first(where: { $0.id == id }) else {
                throw CommandError("No such bookmark")
            }
            settings.mode = b.mode
            settings.bandwidthHz = b.bandwidthHz
            try tuneLocked(b.frequencyHz)

        case "dismissNotice":
            notice = nil
        default:
            throw CommandError("Unknown op \(op)")
        }
    }

    private func tuneLocked(_ hz: Double) throws {
        guard hz.isFinite, hz >= 1_000, hz <= 2_000_000_000 else { throw CommandError("Frequency out of range") }
        settings.vfoHz = hz
        let half = sampleRate * 0.45
        if abs(hz - settings.centerHz) > half {
            if activeKind == .file {
                clampVFO(span: sampleRate)
            } else {
                try centerLocked(hz)
                return
            }
        }
        changed()
        pushReceiver()
    }

    private func centerLocked(_ hz: Double) throws {
        guard activeKind != .file else { throw CommandError("An IQ file cannot be retuned") }
        guard hz.isFinite, hz >= 1_000, hz <= 2_000_000_000 else { throw CommandError("Frequency out of range") }
        settings.centerHz = hz
        clampVFO(span: sampleRate)
        if running, let source {
            do { try source.setCenterFrequency(hz) } catch { notice = ("error", "Retune failed: \(error)", Date()) }
            engine.update(captureCenter: hz)
        }
        changed()
        pushReceiver()
    }

    private func startRecordingLocked(_ kind: StreamKind) {
        guard running else {
            notice = ("info", "Start the radio before recording.", Date())
            return
        }
        let r = kind == .iq ? engine.iqRecorder : engine.audioRecorder
        if r.status.isRecording && r.sessionKind == .manual { return }
        do {
            try FileManager.default.createDirectory(at: settings.recording.folder, withIntermediateDirectories: true)
        } catch {
            notice = ("error", "Cannot use the recordings folder \(settings.recording.folder.path): \(error)", Date())
            return
        }
        r.start()
    }

    private func stopRecordingLocked(_ kind: StreamKind) {
        let r = kind == .iq ? engine.iqRecorder : engine.audioRecorder
        if r.status.isRecording { r.stop() }
    }

    private func saveBookmarks() throws {
        do { try bookmarkStore.save(bookmarks) } catch { throw CommandError("Could not save bookmarks: \(error)") }
    }

    // MARK: Periodic work

    /// 10 Hz: the modem's output into the rows, settings saved a second after they last changed.
    func tick() {
        lock.lock()
        defer { lock.unlock() }
        let batch = engine.modemEvents.drain()
        if batch.isEmpty {
            modem.observeEpoch(batch.epoch)
        } else {
            modem.take(batch, into: &decodeLog, now: engine.modemWorker.utcNow())
        }
        if settingsDirty, Date().timeIntervalSince(lastSave) > 1 {
            settingsDirty = false
            lastSave = Date()
            settings.save()
        }
        if let n = notice, Date().timeIntervalSince(n.at) > 12 { notice = nil }
    }

    func saveNow() {
        lock.withLock { settings.save() }
    }

    // MARK: Snapshots

    /// The spectrum frame to stream: the latest one, cut to the view and pooled (max) to `bins`
    /// points, as bytes (0 = −150 dBFS, 255 = 0 dBFS).
    func spectrumFrame(after sequence: UInt64, average: inout [Float], peak: inout [Float], bins: Int) -> (sequence: UInt64, json: String)? {
        guard let f = engine.frames.readFrame(after: sequence, average: &average, peak: &peak) else { return nil }
        let n = average.count
        guard n > 0, f.spanHz.isFinite, f.centerHz.isFinite else { return nil }
        let start = f.centerHz - f.spanHz / 2
        let window = lock.withLock { view } ?? (start...(start + f.spanHz))
        let lo = max(start, window.lowerBound), hi = min(start + f.spanHz, window.upperBound)
        guard hi > lo else { return nil }
        let first = Int(((lo - start) / f.spanHz * Double(n)).rounded(.down))
        let last = min(n, Int(((hi - start) / f.spanHz * Double(n)).rounded(.up)))
        let count = max(1, last - first)
        let out = min(bins, count)
        var bytes = [UInt8](repeating: 0, count: out)
        for i in 0..<out {
            let a = first + i * count / out, b = max(a + 1, first + (i + 1) * count / out)
            var m: Float = -200
            for k in a..<min(b, n) where average[k] > m { m = average[k] }
            bytes[i] = UInt8(min(255, max(0, ((m + 150) * 1.7).rounded())))
        }
        let startHz = start + Double(first) / Double(n) * f.spanHz
        let endHz = start + Double(first + count) / Double(n) * f.spanHz
        let json = "{\"c\":\(f.centerHz),\"s\":\(f.spanHz),\"a\":\(startHz),\"b\":\(endHz),\"d\":\"\(Data(bytes).base64EncodedString())\"}"
        return (f.sequence, json)
    }

    func snapshot() -> [String: Any] {
        lock.lock()
        defer { lock.unlock() }
        let stats = engine.stats.withLock { $0 }
        let box = modem.box
        func row(_ r: DecodeRow) -> [String: Any] {
            var o: [String: Any] = [
                "id": r.id, "hz": box.rfHz(forAudio: r.frequencyHz), "audioHz": r.frequencyHz,
                "mode": r.mode?.label ?? "", "submode": r.submode, "snr": Double(r.snrDb),
                "text": r.recentText, "quiet": r.isQuiet, "cursor": r.isCursor,
            ]
            if let t = r.utcTime { o["utc"] = t.timeIntervalSince1970 }
            return o
        }
        func recorder(_ r: StreamRecorder) -> [String: Any] {
            let s = r.status
            var o: [String: Any] = ["on": s.isRecording, "auto": s.isAuto, "seconds": s.duration, "bytes": s.bytesWritten,
                                    "preRoll": r.effectivePreRollSeconds, "preRollFill": s.preRollFill]
            if let url = s.url { o["file"] = url.lastPathComponent }
            if let e = s.error { o["error"] = e }
            return o
        }
        var state: [String: Any] = [
            "running": running,
            "source": ["kind": activeKind.rawValue, "chosen": settings.source.rawValue, "name": sourceName,
                       "rate": sampleRate, "file": settings.iqFilePath ?? "", "fileCenterHz": settings.iqFileCenterHz,
                       "sdrplayBuilt": Self.hasSDRplay],
            "centerHz": settings.centerHz,
            "vfoHz": settings.vfoHz,
            "mode": settings.mode.rawValue,
            "modes": DemodMode.allCases.map(\.rawValue),
            "bandwidthHz": settings.bandwidthHz,
            "bandwidthRange": [settings.mode.bandwidthRange.lowerBound, settings.mode.bandwidthRange.upperBound],
            "tuningStep": settings.mode.tuningStep,
            "passband": [passband.lowerBound, passband.upperBound],
            "squelch": ["enabled": settings.squelchEnabled, "db": Double(settings.squelchDb), "open": stats.signalDb > settings.squelchDb],
            "signalDb": Double(stats.signalDb.isFinite ? stats.signalDb : -200),
            "dropped": stats.droppedSamples,
            "underruns": engine.audio.underruns.load(ordering: .relaxed),
            "agc": settings.agc.rawValue,
            "volume": Double(settings.volume),
            "nr": ["enabled": settings.noiseReduction.enabled, "strength": settings.noiseReduction.strength,
                   "available": NoiseReductionSettings.isAvailable(for: settings.mode)],
            "cwPitchHz": settings.cwPitchHz,
            "spectrum": ["fftSize": settings.fftSize, "fps": settings.framesPerSecond, "averaging": Double(settings.averaging),
                         "sizes": LinuxSettings.fftSizes],
            "recording": [
                "audio": recorder(engine.audioRecorder), "iq": recorder(engine.iqRecorder),
                "auto": settings.autoRecord, "folder": settings.recording.folder.path,
                "audioFormat": settings.recording.audioFormat.rawValue, "iqFormat": settings.recording.iqFormat.rawValue,
                "preRoll": settings.recording.preRollSeconds,
                "flac": CoreAudioFile.Encoder.path(for: .flac) != nil,
            ],
            "modem": [
                "mode": modem.settings.mode?.rawValue as Any? ?? NSNull(),
                "modes": ModemControl.offeredModes.map { ["id": $0.rawValue, "label": $0.label] },
                "auto": modem.settings.autoDetect,
                "active": running && modem.isBoxActive(captureCenter: settings.centerHz, captureSpan: sampleRate),
                "box": [box.lowerHz, box.upperHz],
                "live": decodeLog.liveRows.prefix(60).map(row),
                "slots": decodeLog.slotRows.prefix(120).map(row),
            ],
            "bookmarks": bookmarks.map { b -> [String: Any] in
                ["id": b.id.uuidString, "name": b.name, "hz": b.frequencyHz, "mode": b.mode.rawValue, "group": b.group ?? ""]
            },
            "sdrplay": ["lna": settings.sdrplay.lnaState, "gr": settings.sdrplay.ifGainReductionDb,
                        "agc": settings.sdrplay.hardwareAGC, "biasT": settings.sdrplay.biasT, "ppm": settings.sdrplay.ppm],
            "utc": engine.modemWorker.utcNow().timeIntervalSince1970,
        ]
        if let n = notice { state["notice"] = ["level": n.level, "text": n.text] }
        return state
    }

    /// Recent recordings in the folder, newest first.
    func recordings(limit: Int = 40) -> [[String: Any]] {
        let folder = lock.withLock { settings.recording.folder }
        let keys: [URLResourceKey] = [.fileSizeKey, .contentModificationDateKey]
        guard let files = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: keys) else { return [] }
        let audio = Set(["wav", "flac", "m4a", "sigmf-data"])
        return files.filter { audio.contains($0.pathExtension.lowercased()) && !$0.lastPathComponent.contains(".partial.") }
            .compactMap { url -> (URL, Date, Int)? in
                let v = try? url.resourceValues(forKeys: Set(keys))
                return (url, v?.contentModificationDate ?? .distantPast, v?.fileSize ?? 0)
            }
            .sorted { $0.1 > $1.1 }
            .prefix(limit)
            .map { ["name": $0.0.lastPathComponent, "modified": $0.1.timeIntervalSince1970, "bytes": $0.2] }
    }

    var recordingsFolder: URL { lock.withLock { settings.recording.folder } }

    static func formatMHz(_ hz: Double) -> String { String(format: "%.4f MHz", hz / 1e6) }
}
