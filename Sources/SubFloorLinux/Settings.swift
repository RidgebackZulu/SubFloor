import DSPCore
import Foundation
import Modems
import Recording

/// Where SubFloor keeps its files on Linux, following the XDG base directories (as Omarchy does).
enum Paths {
    private static var env: [String: String] { ProcessInfo.processInfo.environment }
    private static var home: URL { FileManager.default.homeDirectoryForCurrentUser }

    static var config: URL {
        let base = env["XDG_CONFIG_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) } ?? home.appendingPathComponent(".config")
        return base.appendingPathComponent("subfloor", isDirectory: true)
    }

    static var settings: URL { config.appendingPathComponent("settings.json") }
    static var bookmarks: URL { config.appendingPathComponent("bookmarks.json") }

    /// `XDG_MUSIC_DIR` from ~/.config/user-dirs.dirs when set, else ~/Music; recordings go in SubFloor/.
    static var recordings: URL {
        var music = home.appendingPathComponent("Music")
        let dirs = config.deletingLastPathComponent().appendingPathComponent("user-dirs.dirs")
        if let text = try? String(contentsOf: dirs, encoding: .utf8) {
            for line in text.split(separator: "\n") where line.hasPrefix("XDG_MUSIC_DIR=") {
                let value = line.dropFirst("XDG_MUSIC_DIR=".count).trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                music = URL(fileURLWithPath: value.replacingOccurrences(of: "$HOME", with: home.path))
            }
        }
        return music.appendingPathComponent("SubFloor", isDirectory: true)
    }
}

enum SourceKind: String, Codable, Sendable {
    case sdrplay, demo, file
}

/// Everything the Linux app remembers between runs (~/.config/subfloor/settings.json).
struct LinuxSettings: Codable, Equatable, Sendable {
    var source: SourceKind = .sdrplay
    var iqFilePath: String?
    var iqFileCenterHz: Double = 14_100_000
    var centerHz: Double = 14_100_000
    var vfoHz: Double = 14_074_000
    var mode: DemodMode = .usb
    var bandwidthHz: Double = DemodMode.usb.defaultBandwidth
    var cwPitchHz: Double = 700
    var squelchEnabled = false
    var squelchDb: Float = -80
    var agc: AGCSpeed = .medium
    var volume: Float = 0.6
    var noiseReduction = NoiseReductionSettings()
    var fftSize = 8192
    var framesPerSecond = 30.0
    var averaging: Float = 0.5
    var modemMode: ModeID?
    var modemAutoDetect = false
    var autoRecord = false
    var recording = RecordingSettings.linuxDefaults
    var sdrplay = SDRplayChoices()

    init() {}

    /// Every key is optional, so a settings file from an older SubFloor still loads.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let d = LinuxSettings()
        source = (try? c.decodeIfPresent(SourceKind.self, forKey: .source)) ?? d.source
        iqFilePath = try? c.decodeIfPresent(String.self, forKey: .iqFilePath)
        iqFileCenterHz = (try? c.decodeIfPresent(Double.self, forKey: .iqFileCenterHz)) ?? d.iqFileCenterHz
        centerHz = (try? c.decodeIfPresent(Double.self, forKey: .centerHz)) ?? d.centerHz
        vfoHz = (try? c.decodeIfPresent(Double.self, forKey: .vfoHz)) ?? d.vfoHz
        mode = (try? c.decodeIfPresent(DemodMode.self, forKey: .mode)) ?? d.mode
        bandwidthHz = (try? c.decodeIfPresent(Double.self, forKey: .bandwidthHz)) ?? mode.defaultBandwidth
        cwPitchHz = (try? c.decodeIfPresent(Double.self, forKey: .cwPitchHz)) ?? d.cwPitchHz
        squelchEnabled = (try? c.decodeIfPresent(Bool.self, forKey: .squelchEnabled)) ?? d.squelchEnabled
        squelchDb = (try? c.decodeIfPresent(Float.self, forKey: .squelchDb)) ?? d.squelchDb
        agc = (try? c.decodeIfPresent(AGCSpeed.self, forKey: .agc)) ?? d.agc
        volume = (try? c.decodeIfPresent(Float.self, forKey: .volume)) ?? d.volume
        noiseReduction = (try? c.decodeIfPresent(NoiseReductionSettings.self, forKey: .noiseReduction)) ?? d.noiseReduction
        fftSize = (try? c.decodeIfPresent(Int.self, forKey: .fftSize)) ?? d.fftSize
        framesPerSecond = (try? c.decodeIfPresent(Double.self, forKey: .framesPerSecond)) ?? d.framesPerSecond
        averaging = (try? c.decodeIfPresent(Float.self, forKey: .averaging)) ?? d.averaging
        modemMode = try? c.decodeIfPresent(ModeID.self, forKey: .modemMode)
        modemAutoDetect = (try? c.decodeIfPresent(Bool.self, forKey: .modemAutoDetect)) ?? d.modemAutoDetect
        autoRecord = (try? c.decodeIfPresent(Bool.self, forKey: .autoRecord)) ?? d.autoRecord
        recording = ((try? c.decodeIfPresent(RecordingSettings.self, forKey: .recording)) ?? d.recording).normalized()
        sdrplay = (try? c.decodeIfPresent(SDRplayChoices.self, forKey: .sdrplay)) ?? d.sdrplay
        normalize()
    }

    static let fftSizes = [1024, 2048, 4096, 8192, 16_384, 32_768, 65_536]

    mutating func normalize() {
        if !Self.fftSizes.contains(fftSize) { fftSize = 8192 }
        framesPerSecond = min(max(framesPerSecond.isFinite ? framesPerSecond : 30, 5), 60)
        averaging = min(max(averaging.isFinite ? averaging : 0.5, 0), 0.95)
        volume = min(max(volume.isFinite ? volume : 0.6, 0), 1)
        bandwidthHz = min(max(bandwidthHz.isFinite ? bandwidthHz : mode.defaultBandwidth, mode.bandwidthRange.lowerBound), mode.bandwidthRange.upperBound)
        squelchDb = min(max(squelchDb.isFinite ? squelchDb : -80, -160), 0)
        cwPitchHz = min(max(cwPitchHz.isFinite ? cwPitchHz : 700, 300), 1_200)
        if let m = modemMode, !ModemControl.offeredModes.contains(m) { modemMode = nil }
        if !centerHz.isFinite || centerHz <= 0 { centerHz = 14_100_000 }
        if !vfoHz.isFinite || vfoHz <= 0 { vfoHz = centerHz }
    }

    static func load() -> LinuxSettings {
        guard let data = try? Data(contentsOf: Paths.settings),
              let s = try? JSONDecoder().decode(LinuxSettings.self, from: data) else { return LinuxSettings() }
        return s
    }

    func save() {
        do {
            try FileManager.default.createDirectory(at: Paths.config, withIntermediateDirectories: true)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            try encoder.encode(self).write(to: Paths.settings, options: .atomic)
        } catch {
            FileHandle.standardError.write(Data("SubFloor: could not save settings: \(error)\n".utf8))
        }
    }
}

/// The SDRplay controls the web UI offers (applied to `SDRplaySettings` when the API is built in).
struct SDRplayChoices: Codable, Equatable, Sendable {
    var lnaState = 3
    var ifGainReductionDb = 40
    var hardwareAGC = false
    var biasT = false
    var ppm = 0.0
}

extension RecordingSettings {
    /// macOS records audio to FLAC by default; on Linux that takes the `flac` tool, so without it the
    /// default is WAV (still lossless).
    static var linuxDefaults: RecordingSettings {
        var s = RecordingSettings()
        s.folderPath = Paths.recordings.path
        if CoreAudioFile.Encoder.path(for: .flac) == nil { s.audioFormat = .wav }
        return s.normalized()
    }
}
