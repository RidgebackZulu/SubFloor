#if !canImport(AudioToolbox)
import Foundation

/// Linux: FLAC or Apple Lossless without CoreAudio. The samples go to a WAV beside the target as they
/// arrive (so a crash still leaves the audio), and `finalize` encodes it with the `flac` tool (FLAC) or
/// `ffmpeg` (Apple Lossless in .m4a), then removes the WAV. Both are lossless, so the file holds
/// exactly the samples the recorder produced, as on macOS.
public final class CoreAudioFile: RecordingFile {
    public let url: URL
    public let layout: StreamLayout
    private let format: FileFormat
    private let staging: URL
    private var wav: WAVFile?

    public var bytesWritten: Int { wav?.bytesWritten ?? stagedBytes }
    private var stagedBytes = 0

    public init(url: URL, layout: StreamLayout, format: FileFormat) throws {
        self.url = url
        self.layout = layout
        self.format = format
        guard !layout.sampleFormat.isFloat else { throw RecordingError.unsupported("\(format.label) holds integer samples only") }
        guard Encoder.path(for: format) != nil else {
            let tool = format == .flac ? "flac" : "ffmpeg"
            throw RecordingError.unsupported("\(format.label) needs the \(tool) tool on Linux (sudo pacman -S \(tool)); or record to WAV")
        }
        staging = url.deletingPathExtension().appendingPathExtension("partial.wav")
        wav = try WAVFile(url: staging, layout: layout)
    }

    public func write(_ bytes: UnsafeRawBufferPointer) throws { try wav?.write(bytes) }

    public func checkpoint() throws { try wav?.checkpoint() }

    public func finalize() throws {
        guard let wav else { return }
        self.wav = nil
        stagedBytes = wav.bytesWritten
        try wav.finalize()
        try Encoder.encode(staging, to: url, format: format)
        try? FileManager.default.removeItem(at: staging)
    }

    public enum Encoder {
        public static func path(for format: FileFormat) -> String? {
            let tool = format == .flac ? "flac" : "ffmpeg"
            let dirs = (ProcessInfo.processInfo.environment["PATH"] ?? "/usr/local/bin:/usr/bin:/bin").split(separator: ":")
            return dirs.map { "\($0)/\(tool)" }.first { FileManager.default.isExecutableFile(atPath: $0) }
        }

        static func encode(_ source: URL, to target: URL, format: FileFormat) throws {
            guard let tool = path(for: format) else { throw RecordingError.unsupported("No encoder for \(format.label)") }
            let arguments: [String] = format == .flac
                ? ["--silent", "--force", "--best", "-o", target.path, source.path]
                : ["-hide_banner", "-loglevel", "error", "-y", "-i", source.path, "-c:a", "alac", target.path]
            let process = Process()
            process.executableURL = URL(fileURLWithPath: tool)
            process.arguments = arguments
            process.standardOutput = FileHandle.nullDevice
            let errors = Pipe()
            process.standardError = errors
            try process.run()
            let message = errors.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else {
                let why = String(decoding: message, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                throw RecordingError.coreAudio(process.terminationStatus, "Encoding \(target.lastPathComponent)\(why.isEmpty ? "" : ": \(why)")")
            }
        }
    }
}
#endif
