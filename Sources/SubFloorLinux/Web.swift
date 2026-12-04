import Foundation
import Glibc

enum SubFloorVersion {
    static let string = ProcessInfo.processInfo.environment["SUBFLOOR_VERSION"] ?? "0.9-linux"
}

/// The browser windows' event streams: the spectrum at the frame rate, the state when it changes
/// (at most 5 times a second), and the Omarchy theme when it is switched.
final class EventHub: @unchecked Sendable {
    private let lock = NSLock()
    private var streams: [HTTPServer.EventStream] = []
    private var lastState = ""
    private var theme = OmarchyTheme.load()

    func add(_ stream: HTTPServer.EventStream) {
        let theme = lock.withLock { () -> OmarchyTheme in
            streams.append(stream)
            lastState = ""   // the newcomer needs the state
            return self.theme
        }
        stream.send(event: "theme", data: Self.json(theme.json))
    }

    private func broadcast(event: String, data: String) {
        let targets = lock.withLock { streams }
        var gone = false
        for s in targets where !s.send(event: event, data: data) { gone = true }
        if gone { lock.withLock { streams.removeAll { !$0.isOpen } } }
    }

    var hasListeners: Bool { lock.withLock { !streams.isEmpty } }

    /// Called once when every window has been closed for `idleQuitAfter` seconds (after at least one
    /// was open), so closing SubFloor's window quits it as it would any desktop app.
    var onAllWindowsClosed: (@Sendable () -> Void)?
    var idleQuitAfter: TimeInterval = 15

    static func json(_ object: Any) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return "{}" }
        return String(decoding: data, as: UTF8.self)
    }

    /// Starts the threads that feed the streams and tick the radio.
    func run(radio: Radio) {
        let ticker = Thread { [unowned self] in
            var fingerprint = OmarchyTheme.fingerprint()
            var n = 0
            var lastListener: Date?
            while true {
                radio.tick()
                if hasListeners {
                    lastListener = Date()
                } else if let last = lastListener, Date().timeIntervalSince(last) > idleQuitAfter, let quit = onAllWindowsClosed {
                    lastListener = nil
                    quit()
                }
                if n % 2 == 0, hasListeners {
                    let state = Self.json(radio.snapshot())
                    let fresh = lock.withLock { () -> Bool in
                        guard state != lastState else { return false }
                        lastState = state
                        return true
                    }
                    if fresh { broadcast(event: "state", data: state) }
                }
                if n % 20 == 0 {
                    let now = OmarchyTheme.fingerprint()
                    if now != fingerprint {
                        fingerprint = now
                        let t = OmarchyTheme.load()
                        lock.withLock { theme = t }
                        broadcast(event: "theme", data: Self.json(t.json))
                    }
                }
                n += 1
                Thread.sleep(forTimeInterval: 0.1)
            }
        }
        ticker.name = "SubFloor ticker"
        ticker.start()

        let spectrum = Thread { [unowned self] in
            var sequence: UInt64 = 0
            var average: [Float] = [], peak: [Float] = []
            while true {
                if hasListeners, let frame = radio.spectrumFrame(after: sequence, average: &average, peak: &peak, bins: 2_048) {
                    sequence = frame.sequence
                    broadcast(event: "spectrum", data: frame.json)
                }
                Thread.sleep(forTimeInterval: 1.0 / 90)
            }
        }
        spectrum.name = "SubFloor spectrum"
        spectrum.start()
    }
}

/// The HTTP routes: the page, the state, commands, and the recordings folder.
final class WebRoutes: @unchecked Sendable {
    let radio: Radio
    let events: EventHub
    var onQuit: (@Sendable () -> Void)?
    private let webRoot: URL?

    init(radio: Radio, events: EventHub) {
        self.radio = radio
        self.events = events
        webRoot = Self.findWebRoot()
        if webRoot == nil {
            FileHandle.standardError.write(Data("subfloor: the web UI files were not found; set SUBFLOOR_WEB_DIR\n".utf8))
        }
    }

    /// The UI's files: `SUBFLOOR_WEB_DIR`, beside the executable (the SwiftPM resource bundle, or an
    /// installed `share/subfloor/Web`), then the XDG data directories.
    static func findWebRoot() -> URL? {
        let fm = FileManager.default
        var candidates: [URL] = []
        let env = ProcessInfo.processInfo.environment
        if let dir = env["SUBFLOOR_WEB_DIR"], !dir.isEmpty { candidates.append(URL(fileURLWithPath: dir)) }
        let exe = URL(fileURLWithPath: (try? fm.destinationOfSymbolicLink(atPath: "/proc/self/exe")) ?? CommandLine.arguments[0])
        let bin = exe.deletingLastPathComponent()
        candidates.append(bin.appendingPathComponent("SubFloor_SubFloorLinux.resources/Web"))
        candidates.append(bin.appendingPathComponent("../share/subfloor/Web").standardizedFileURL)
        candidates.append(bin.appendingPathComponent("../lib/subfloor/SubFloor_SubFloorLinux.resources/Web").standardizedFileURL)
        let dataHome = env["XDG_DATA_HOME"].flatMap { $0.isEmpty ? nil : $0 } ?? fm.homeDirectoryForCurrentUser.appendingPathComponent(".local/share").path
        candidates.append(URL(fileURLWithPath: dataHome).appendingPathComponent("subfloor/Web"))
        candidates.append(URL(fileURLWithPath: "/usr/share/subfloor/Web"))
        return candidates.first { fm.fileExists(atPath: $0.appendingPathComponent("index.html").path) }
    }

    func handle(_ r: HTTPServer.Request) -> HTTPServer.Response {
        switch (r.method, r.path) {
        case ("GET", "/api/state"):
            return .json(radio.snapshot())
        case ("POST", "/api/cmd"):
            guard let object = try? JSONSerialization.jsonObject(with: r.body), let command = object as? [String: Any] else {
                return .json(["ok": false, "error": "Bad JSON"], status: 400)
            }
            do {
                try radio.perform(command)
                return .json(["ok": true])
            } catch {
                return .json(["ok": false, "error": "\(error)"], status: 400)
            }
        case ("GET", "/api/recordings"):
            return .json(["folder": radio.recordingsFolder.path, "files": radio.recordings()])
        case ("POST", "/api/open-folder"):
            let folder = radio.recordingsFolder
            try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            AppWindow.spawn(["xdg-open", folder.path])
            return .json(["ok": true])
        case ("POST", "/api/quit"):
            onQuit?()
            return .json(["ok": true])
        case ("GET", _) where r.path.hasPrefix("/recordings/"):
            return recording(String(r.path.dropFirst("/recordings/".count)))
        case ("GET", _):
            return staticFile(r.path)
        default:
            return .text("Not found", status: 404)
        }
    }

    private func recording(_ encoded: String) -> HTTPServer.Response {
        let name = encoded.removingPercentEncoding ?? encoded
        // A bare file name in the recordings folder: no paths, no hidden files.
        guard !name.isEmpty, !name.contains("/"), !name.hasPrefix(".") else { return .text("Not found", status: 404) }
        let url = radio.recordingsFolder.appendingPathComponent(name)
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe) else { return .text("Not found", status: 404) }
        let type = ["wav": "audio/wav", "flac": "audio/flac", "m4a": "audio/mp4"][url.pathExtension.lowercased()] ?? "application/octet-stream"
        return HTTPServer.Response(status: 200, contentType: type, body: data)
    }

    private func staticFile(_ path: String) -> HTTPServer.Response {
        guard let root = webRoot else { return .text("SubFloor's web UI files are missing (see SUBFLOOR_WEB_DIR).", status: 500) }
        let name = path == "/" ? "index.html" : String(path.dropFirst())
        guard !name.contains(".."), !name.hasPrefix("/"),
              let data = try? Data(contentsOf: root.appendingPathComponent(name)) else { return .text("Not found", status: 404) }
        let types = ["html": "text/html; charset=utf-8", "js": "text/javascript; charset=utf-8", "css": "text/css; charset=utf-8",
                     "svg": "image/svg+xml", "png": "image/png", "json": "application/json", "webmanifest": "application/manifest+json"]
        var response = HTTPServer.Response(status: 200, contentType: types[(name as NSString).pathExtension] ?? "application/octet-stream", body: data)
        response.headers["Content-Security-Policy"] = "default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'self' 'unsafe-inline'"
        return response
    }
}

/// Opens the UI as an app window: Omarchy's web-app launcher when it is there (a Chromium-family
/// browser in --app mode, as Omarchy's own web apps run), else a Chromium-family browser directly,
/// else the default browser.
enum AppWindow {
    static func open(port: UInt16) -> Bool {
        let url = "http://127.0.0.1:\(port)/"
        if let launcher = which("omarchy-launch-webapp") { return spawn([launcher, url]) }
        for browser in ["chromium", "brave", "google-chrome-stable", "google-chrome", "microsoft-edge-stable", "vivaldi-stable"] {
            if let path = which(browser) { return spawn([path, "--app=\(url)", "--class=SubFloor"]) }
        }
        if let open = which("xdg-open") { return spawn([open, url]) }
        return false
    }

    static func which(_ name: String) -> String? {
        let dirs = (ProcessInfo.processInfo.environment["PATH"] ?? "/usr/local/bin:/usr/bin:/bin").split(separator: ":")
        return dirs.map { "\($0)/\(name)" }.first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    /// Starts `command` in its own session, so it outlives SubFloor and ignores its Ctrl-C.
    @discardableResult
    static func spawn(_ command: [String]) -> Bool {
        guard let first = command.first, let exe = first.hasPrefix("/") ? first : which(first) else { return false }
        let p = Process()
        if let setsid = which("setsid") {
            p.executableURL = URL(fileURLWithPath: setsid)
            p.arguments = ["-f", exe] + command.dropFirst()
        } else {
            p.executableURL = URL(fileURLWithPath: exe)
            p.arguments = Array(command.dropFirst())
        }
        p.standardOutput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        p.standardInput = FileHandle.nullDevice
        do { try p.run() } catch { return false }
        return true
    }
}
