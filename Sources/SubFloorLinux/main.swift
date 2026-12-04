import Foundation
import Glibc

// SubFloor for Linux (Omarchy, Arch and friends): the macOS app's receiver engine, with its window
// served as a local web page and opened as an Omarchy web app (a Chromium --app window).

let usage = """
    Usage: subfloor [options]

      --port N            Serve the UI on 127.0.0.1:N (default 7355)
      --no-window         Run in the background without a window (keeps running when no
                          window is open, e.g. to auto-record); open the address to see it
      --demo              Use the built-in demo signal instead of the radio
      --iq FILE.wav       Play an IQ recording (SubFloor or SDR# style WAV)
      --iq-center HZ      The IQ file's centre frequency (default: from the settings)
      --version           Print the version
      -h, --help          This help

    Settings: ~/.config/subfloor/settings.json   Bookmarks: ~/.config/subfloor/bookmarks.json
    Recordings: ~/Music/SubFloor (XDG_MUSIC_DIR)
    """

var port: UInt16 = 7355
var openWindow = true
var settings = LinuxSettings.load()
var arguments = CommandLine.arguments.dropFirst()
while let arg = arguments.popFirst() {
    switch arg {
    case "--port":
        guard let v = arguments.popFirst().flatMap(UInt16.init), v > 0 else { print(usage); exit(2) }
        port = v
    case "--no-window", "--headless": openWindow = false
    case "--demo": settings.source = .demo
    case "--iq":
        guard let path = arguments.popFirst() else { print(usage); exit(2) }
        settings.source = .file
        settings.iqFilePath = (path as NSString).expandingTildeInPath
    case "--iq-center":
        guard let hz = arguments.popFirst().flatMap(Double.init), hz > 0 else { print(usage); exit(2) }
        settings.iqFileCenterHz = hz
    case "--version": print("SubFloor \(SubFloorVersion.string) for Linux"); exit(0)
    case "-h", "--help": print(usage); exit(0)
    default:
        FileHandle.standardError.write(Data("subfloor: unknown option \(arg)\n\n\(usage)\n".utf8))
        exit(2)
    }
}

signal(SIGPIPE, SIG_IGN)
/// Written at once (print is block-buffered when stdout is a file or a journal).
func say(_ line: String) { FileHandle.standardOutput.write(Data((line + "\n").utf8)) }

let radio = Radio(settings: settings)
let events = EventHub()
let web = WebRoutes(radio: radio, events: events)
let server = HTTPServer(port: port, handler: web.handle, onStream: events.add)
do {
    try server.start()
} catch {
    // Another SubFloor is probably serving already: show its window instead of failing.
    FileHandle.standardError.write(Data("subfloor: \(error)\n".utf8))
    if openWindow, AppWindow.open(port: port) { exit(0) }
    exit(1)
}

radio.start()
if openWindow {
    // Closing the window quits (a reload or a second window within the grace period does not).
    events.onAllWindowsClosed = {
        DispatchQueue.main.async {
            say("SubFloor: the window was closed; stopping.")
            radio.stop()
            radio.saveNow()
            exit(0)
        }
    }
}
events.run(radio: radio)

let address = "http://127.0.0.1:\(port)/"
say("SubFloor is running at \(address)  (Ctrl-C to quit)")
if openWindow, !AppWindow.open(port: port) {
    say("Open \(address) in a browser.")
}

/// Quitting stops the radio first, so every recording is finalised and the settings are saved.
let quitSources = [SIGINT, SIGTERM, SIGHUP].map { sig -> DispatchSourceSignal in
    signal(sig, SIG_IGN)
    let source = DispatchSource.makeSignalSource(signal: sig, queue: .main)
    source.setEventHandler {
        say("SubFloor: stopping…")
        radio.stop()
        radio.saveNow()
        exit(0)
    }
    source.resume()
    return source
}
web.onQuit = {
    DispatchQueue.main.async {
        radio.stop()
        radio.saveNow()
        exit(0)
    }
}

dispatchMain()
