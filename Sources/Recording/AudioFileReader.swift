import Foundation

/// Reads a recording's audio as float samples in [-1, 1] without AVFoundation: WAV (16/24/32-bit
/// integer or 32-bit float), and FLAC or Apple Lossless through the `flac` or `ffmpeg` tool. Used on
/// Linux, where AVAudioFile does not exist.
public struct AudioFileReader: Sendable {
    public let sampleRate: Double
    public let channels: Int
    /// Interleaved samples.
    public let samples: [Float]

    public var frames: Int { channels > 0 ? samples.count / channels : 0 }

    /// The first channel (or the mean of all channels when `mix`).
    public func mono(mix: Bool = false) -> [Float] {
        guard channels > 1 else { return samples }
        var out = [Float](repeating: 0, count: frames)
        for f in 0..<frames {
            if mix {
                var s: Float = 0
                for c in 0..<channels { s += samples[f * channels + c] }
                out[f] = s / Float(channels)
            } else {
                out[f] = samples[f * channels]
            }
        }
        return out
    }

    public enum ReadError: Error, CustomStringConvertible {
        case unreadable(String)
        public var description: String {
            switch self { case .unreadable(let why): why }
        }
    }

    public init(url: URL) throws {
        let data: Data
        switch url.pathExtension.lowercased() {
        case "wav", "wave":
            data = try Data(contentsOf: url, options: .mappedIfSafe)
        case "flac":
            data = try Self.decode(url, tool: "flac", arguments: ["--decode", "--silent", "--stdout", url.path])
        default:
            data = try Self.decode(url, tool: "ffmpeg", arguments: ["-hide_banner", "-loglevel", "error", "-i", url.path, "-f", "wav", "-c:a", "pcm_f32le", "-"])
        }
        try self.init(wav: data)
    }

    /// Parses a RIFF/WAVE file held in memory.
    public init(wav data: Data) throws {
        let bytes = [UInt8](data)
        func u16(_ o: Int) -> Int { Int(bytes[o]) | Int(bytes[o + 1]) << 8 }
        func u32(_ o: Int) -> Int { u16(o) | u16(o + 2) << 16 }
        guard bytes.count >= 12, bytes[0..<4].elementsEqual("RIFF".utf8), bytes[8..<12].elementsEqual("WAVE".utf8) else {
            throw ReadError.unreadable("Not a WAV file")
        }
        var at = 12
        var format = 0, channels = 0, rate = 0, bits = 0
        var dataRange: Range<Int>?
        while at + 8 <= bytes.count {
            let id = String(decoding: bytes[at..<(at + 4)], as: UTF8.self)
            var size = u32(at + 4)
            let body = at + 8
            // A streamed WAV (flac/ffmpeg to stdout) may give 0 or 0xFFFFFFFF for the data size.
            if id == "data", size == 0 || size == 0xFFFF_FFFF || body + size > bytes.count { size = bytes.count - body }
            if id == "fmt ", body + 16 <= bytes.count {
                format = u16(body); channels = u16(body + 2); rate = u32(body + 4); bits = u16(body + 14)
                if format == 0xFFFE, body + 26 <= bytes.count { format = u16(body + 24) }   // WAVE_FORMAT_EXTENSIBLE
            } else if id == "data" {
                dataRange = body..<min(bytes.count, body + size)
                break
            }
            at = body + size + (size & 1)
        }
        guard let range = dataRange, channels > 0, rate > 0 else { throw ReadError.unreadable("WAV file has no audio") }
        sampleRate = Double(rate)
        self.channels = channels
        let width = bits / 8
        guard width > 0 else { throw ReadError.unreadable("WAV sample size \(bits)") }
        let count = range.count / width
        var out = [Float](repeating: 0, count: count)
        switch (format, bits) {
        case (1, 16):
            for i in 0..<count { out[i] = Float(Int16(truncatingIfNeeded: u16(range.lowerBound + 2 * i))) / 32_768 }
        case (1, 24):
            for i in 0..<count {
                let o = range.lowerBound + 3 * i
                let raw = Int32(bytes[o]) | Int32(bytes[o + 1]) << 8 | Int32(bytes[o + 2]) << 16
                out[i] = Float((raw << 8) >> 8) / 8_388_608
            }
        case (1, 32):
            for i in 0..<count { out[i] = Float(Int32(truncatingIfNeeded: u32(range.lowerBound + 4 * i))) / 2_147_483_648 }
        case (3, 32):
            for i in 0..<count { out[i] = Float(bitPattern: UInt32(u32(range.lowerBound + 4 * i))) }
        default:
            throw ReadError.unreadable("Unsupported WAV encoding (format \(format), \(bits) bits)")
        }
        samples = out
    }

    private static func decode(_ url: URL, tool: String, arguments: [String]) throws -> Data {
        let dirs = (ProcessInfo.processInfo.environment["PATH"] ?? "/usr/local/bin:/usr/bin:/bin").split(separator: ":")
        guard let path = dirs.map({ "\($0)/\(tool)" }).first(where: { FileManager.default.isExecutableFile(atPath: $0) }) else {
            throw ReadError.unreadable("Reading \(url.lastPathComponent) needs the \(tool) tool")
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        let out = Pipe()
        process.standardOutput = out
        process.standardError = FileHandle.nullDevice
        try process.run()
        let data = out.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw ReadError.unreadable("\(tool) could not read \(url.lastPathComponent)") }
        return data
    }
}
