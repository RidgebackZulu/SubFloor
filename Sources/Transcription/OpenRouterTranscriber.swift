import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Sends one request and returns the raw reply. A seam so tests can script replies and never touch
/// the network.
public protocol HTTPTransport: Sendable {
    func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse)
}

/// The real transport, over `URLSession.shared`.
public struct URLSessionTransport: HTTPTransport {
    public init() {}

    public func send(_ request: URLRequest) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
        return (data, http)
    }
}

/// Why a transcription request failed. Reasons never contain the API key.
public enum TranscriptionError: Error, Equatable, Sendable {
    /// 401 or 403: the key is wrong or revoked. Retrying cannot help.
    case rejectedKey
    /// 402: the OpenRouter account has no credit left.
    case outOfCredit
    /// Another 4xx, or a reply that could not be read. Retrying the same audio will fail the same way.
    case badRequest(String)
    /// A busy server or a dropped connection. Worth trying again later. `offline` marks a failure that means
    /// the network itself is down (no connection, no DNS, a timeout), so other recordings would fail the same way.
    case transient(String, offline: Bool = false)

    /// The reason to show the user.
    public var message: String {
        switch self {
        case .rejectedKey: "OpenRouter rejected the key"
        case .outOfCredit: "OpenRouter account is out of credit"
        case .badRequest(let reason), .transient(let reason, _): reason
        }
    }

    /// Whether the network looked down: the queue starts nothing new until this one's retry.
    public var isOffline: Bool {
        if case .transient(_, offline: true) = self { return true }
        return false
    }

    /// Whether the queue should retry later.
    public var isRetryable: Bool {
        if case .transient = self { return true }
        return false
    }
}

/// One translated phrase, with the times of the Whisper segment it translates (seconds into the recording).
public struct TranslatedSegment: Codable, Equatable, Sendable {
    public var start: Double
    public var end: Double
    public var text: String

    public init(start: Double, end: Double, text: String) {
        self.start = start
        self.end = end
        self.text = text
    }
}

/// An English translation of a transcript, segment by segment.
public struct TranscriptTranslation: Codable, Equatable, Sendable {
    public var model: String
    public var segments: [TranslatedSegment]
    /// Dollars billed for the translation, or nil when OpenRouter reported none.
    public var costUSD: Double?

    public init(model: String, segments: [TranslatedSegment], costUSD: Double?) {
        self.model = model
        self.segments = segments
        self.costUSD = costUSD
    }

    /// The segments joined with spaces.
    public var text: String { segments.map(\.text).joined(separator: " ") }
}

/// What is saved beside a recording: every reply, whole, plus enough to re-classify it later.
/// A recording that was labelled without being sent has `note` set and no chunks.
/// Version 2 adds `spokenLanguage`, `translation` and `translationNote`; version 1 sidecars still read.
public struct StoredTranscript: Codable, Equatable, Sendable {
    public var version: Int
    public var file: String
    public var model: String
    /// The language asked for, or nil for auto-detect.
    public var language: String?
    public var createdAt: Date
    public var durationSeconds: Double
    /// Dollars billed, or nil when OpenRouter reported none.
    public var costUSD: Double?
    /// "silent" or "too short" when labelled without sending; otherwise nil.
    public var note: String?
    public var chunks: [TranscriptChunk]
    /// The language Whisper reported, as it spelled it (e.g. "korean"); nil when none was reported.
    public var spokenLanguage: String?
    /// The English translation, when the spoken language wasn't English and one was made.
    public var translation: TranscriptTranslation?
    /// Why there is no translation when one was wanted, e.g. "Couldn't translate: the reply wasn't a translation."
    public var translationNote: String?

    public init(version: Int = 2, file: String, model: String, language: String?, createdAt: Date,
                durationSeconds: Double, costUSD: Double?, note: String?, chunks: [TranscriptChunk],
                spokenLanguage: String? = nil, translation: TranscriptTranslation? = nil, translationNote: String? = nil) {
        self.version = version
        self.file = file
        self.model = model
        self.language = language
        self.createdAt = createdAt
        self.durationSeconds = durationSeconds
        self.costUSD = costUSD
        self.note = note
        self.chunks = chunks
        self.spokenLanguage = spokenLanguage
        self.translation = translation
        self.translationNote = translationNote
    }

    /// True when the speech was English or no language was reported: nothing to translate.
    public var isEnglish: Bool {
        guard let spokenLanguage else { return true }
        return ["en", "eng", "english"].contains(spokenLanguage.lowercased())
    }

    /// The first non-empty language the replies report: what `spokenLanguage` is set from.
    public var reportedLanguage: String? {
        chunks.lazy.compactMap(\.response.language).first { !$0.isEmpty }
    }

    /// The transcript as English chunks for display and search: the translation (one chunk at offset 0 whose
    /// segments carry the absolute times) when there is one, else `chunks`.
    public var englishChunks: [TranscriptChunk] {
        guard let translation else { return chunks }
        let segments = translation.segments.map { WhisperResponse.Segment(start: $0.start, end: $0.end, text: $0.text) }
        return [TranscriptChunk(offsetSeconds: 0, response: WhisperResponse(
            text: translation.text, language: "en", duration: durationSeconds, segments: segments))]
    }
}

/// Speech-to-text through OpenRouter's `/audio/transcriptions` endpoint.
public struct OpenRouterTranscriber: Sendable {
    public static let endpoint = URL(string: "https://openrouter.ai/api/v1/audio/transcriptions")!
    public static let defaultModel = "openai/whisper-large-v3"
    /// Seconds to wait for one chunk's reply.
    public static let requestTimeout: TimeInterval = 90
    /// Dollars per second of audio, for the cost estimate shown before a batch is sent.
    public static let pricePerSecond: [String: Double] = ["openai/whisper-large-v3": 0.000008]

    private let apiKey: String
    private let model: String
    private let language: String?
    private let transport: any HTTPTransport

    /// `language` is an ISO 639-1 code, or nil to let the model detect it.
    public init(apiKey: String, model: String, language: String?, transport: any HTTPTransport = URLSessionTransport()) {
        self.apiKey = apiKey
        self.model = model
        self.language = language
        self.transport = transport
    }

    private struct Body: Encodable {
        struct Audio: Encodable { var data: String, format: String }
        var model: String
        var inputAudio: Audio
        var responseFormat = "verbose_json"
        var timestampGranularities = ["word", "segment"]
        var language: String?

        private enum CodingKeys: String, CodingKey {
            case model, language
            case inputAudio = "input_audio"
            case responseFormat = "response_format"
            case timestampGranularities = "timestamp_granularities"
        }
    }

    /// The HTTP request for one chunk. Throws only if the JSON body cannot be encoded.
    public func request(for chunk: PreparedChunk) throws -> URLRequest {
        var request = URLRequest(url: Self.endpoint, timeoutInterval: Self.requestTimeout)
        request.httpMethod = "POST"
        request.setValue("Bearer \(apiKey)", forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(
            Body(model: model, inputAudio: .init(data: chunk.wav.base64EncodedString(), format: "wav"), language: language))
        return request
    }

    /// Sends one chunk and decodes the reply. Throws `TranscriptionError`, or `CancellationError`
    /// if the task was cancelled. A `URLError.cancelled` outside a cancelled task is a dropped
    /// connection, so it is `.transient`.
    public func transcribe(_ chunk: PreparedChunk) async throws -> WhisperResponse {
        try await reply(to: chunk).response
    }

    /// Sends one chunk and keeps the reply whole, timed from the chunk's offset. Throws as `transcribe(_:)`.
    public func reply(to chunk: PreparedChunk) async throws -> TranscriptChunk {
        let data: Data
        let http: HTTPURLResponse
        do {
            (data, http) = try await transport.send(try request(for: chunk))
        } catch let error as CancellationError {
            throw error
        } catch let error as URLError where error.code == .cancelled && Task.isCancelled {
            throw CancellationError()
        } catch let error as URLError {
            throw TranscriptionError.transient(scrub(error.localizedDescription), offline: Self.offlineCodes.contains(error.code))
        } catch {
            throw TranscriptionError.badRequest(scrub("Could not send the request"))
        }
        switch http.statusCode {
        case 200:
            do {
                return try TranscriptChunk(offsetSeconds: chunk.offsetSeconds, raw: JSONDecoder().decode(JSONValue.self, from: data))
            } catch {
                throw TranscriptionError.badRequest("Unreadable reply from OpenRouter")
            }
        case 401, 403: throw TranscriptionError.rejectedKey
        case 402: throw TranscriptionError.outOfCredit
        case 408, 429, 500...599: throw TranscriptionError.transient("OpenRouter is busy (HTTP \(http.statusCode))")
        default: throw TranscriptionError.badRequest(scrub(errorMessage(in: data) ?? "HTTP \(http.statusCode)"))
        }
    }

    /// Sends a prepared recording and gathers the replies. A silent or too-short recording is
    /// labelled without a request.
    public func transcribe(file: String, audio: PreparedAudio, now: Date) async throws -> StoredTranscript {
        func stored(note: String?, seconds: Double, cost: Double?, chunks: [TranscriptChunk]) -> StoredTranscript {
            StoredTranscript(file: file, model: model, language: language, createdAt: now, durationSeconds: seconds,
                             costUSD: cost, note: note, chunks: chunks,
                             spokenLanguage: chunks.lazy.compactMap(\.response.language).first { !$0.isEmpty })
        }
        switch audio {
        case .silent:
            return stored(note: "silent", seconds: 0, cost: nil, chunks: [])
        case .tooShort(let seconds):
            return stored(note: "too short", seconds: seconds, cost: nil, chunks: [])
        case .chunks(let prepared):
            var replies: [TranscriptChunk] = []
            for chunk in prepared {
                try Task.checkCancellation()
                replies.append(try await reply(to: chunk))
            }
            let costs = replies.compactMap { $0.response.usage?.cost }
            return stored(note: nil, seconds: prepared.reduce(0) { $0 + $1.seconds },
                          cost: costs.isEmpty ? nil : costs.reduce(0, +), chunks: replies)
        }
    }

    /// The app's transcription: reads and prepares the recording at `url`, then sends it, all on a
    /// detached task so the blocking decode never runs on the caller's executor (the main actor).
    /// Arguments: recording file name, its URL, model, language (nil for auto-detect), API key.
    /// Cancelling the caller cancels the work. A recording that cannot be read is `.badRequest`.
    public static let liveTranscribe: @Sendable (String, URL, String, String?, String) async throws -> StoredTranscript = {
        file, url, model, language, apiKey in
        let work = Task.detached(priority: .utility) { () async throws -> StoredTranscript in
            let audio: PreparedAudio
            do { audio = try TranscriptionAudio.prepare(url: url) } catch {
                throw TranscriptionError.badRequest("Couldn't read the recording: \(error.localizedDescription)")
            }
            return try await OpenRouterTranscriber(apiKey: apiKey, model: model, language: language)
                .transcribe(file: file, audio: audio, now: Date())
        }
        return try await withTaskCancellationHandler { try await work.value } onCancel: { work.cancel() }
    }

    /// The connection failures that mean the network is down, rather than one request going wrong.
    static let offlineCodes: Set<URLError.Code> = [.notConnectedToInternet, .networkConnectionLost, .timedOut,
                                                   .cannotFindHost, .cannotConnectToHost, .dnsLookupFailed]

    /// `{"error":{"message":"..."}}`, if the body has that shape.
    private func errorMessage(in data: Data) -> String? {
        struct Reply: Decodable { struct Failure: Decodable { var message: String? }; var error: Failure? }
        return (try? JSONDecoder().decode(Reply.self, from: data))?.error?.message
    }

    /// Hides the key if a server or system message echoes it.
    private func scrub(_ reason: String) -> String {
        apiKey.isEmpty ? reason : reason.replacingOccurrences(of: apiKey, with: "•••")
    }
}

/// The key is held privately, but Swift's default description, `dump` and `Mirror` print private
/// stored properties. These print it as "•••", so a transcriber in a log or a debugger shows no key.
extension OpenRouterTranscriber: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "OpenRouterTranscriber(apiKey: •••, model: \(model), language: \(language ?? "auto"))"
    }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(self, children: ["apiKey": "•••", "model": model, "language": language as Any,
                                "transport": String(describing: type(of: transport))],
               displayStyle: .struct)
    }
}
