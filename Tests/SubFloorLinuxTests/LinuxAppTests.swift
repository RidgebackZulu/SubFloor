import Foundation
import Testing
import DSPCore
@testable import SubFloorLinux

@Suite(.serialized) struct OmarchyThemeTests {
    @Test func parsesAlacrittySections() {
        let toml = """
            [colors.primary]
            background = "#1a1b26"
            foreground = '0xa9b1d6'   # a comment

            [colors.normal]
            red = "#f7768e"
            blue = "#7aa2f7ff"
            bogus = "not a colour"
            """
        let c = OmarchyTheme.parse(toml)
        #expect(c["primary.background"] == "#1a1b26")
        #expect(c["primary.foreground"] == "#a9b1d6")
        #expect(c["normal.red"] == "#f7768e")
        #expect(c["normal.blue"] == "#7aa2f7")
        #expect(c["bogus"] == nil && c["normal.bogus"] == nil)
    }

    @Test func loadsATheme() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("subfloor-theme-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        try """
            accent = "#ff9e64"
            background = "#eff1f5"
            foreground = "#4c4f69"
            color1 = "#d20f39"
            """.write(to: dir.appendingPathComponent("colors.toml"), atomically: true, encoding: .utf8)
        setenv("SUBFLOOR_THEME_DIR", dir.path, 1)
        defer { unsetenv("SUBFLOOR_THEME_DIR") }
        let t = OmarchyTheme.load()
        #expect(t.background == "#eff1f5")
        #expect(t.accent == "#ff9e64")
        #expect(t.red == "#d20f39")
        #expect(t.green == OmarchyTheme.fallback.green)
        #expect(t.isLight)
    }

    @Test func missingThemeFallsBack() {
        setenv("SUBFLOOR_THEME_DIR", "/nonexistent/subfloor-theme", 1)
        defer { unsetenv("SUBFLOOR_THEME_DIR") }
        #expect(OmarchyTheme.load() == .fallback)
    }

    @Test func mixing() {
        #expect(OmarchyTheme.mix("#000000", "#ffffff", 0.5) == "#808080")
        #expect(OmarchyTheme.luminance("#ffffff") > 0.99)
    }
}

struct HTTPServerTests {
    /// Only loopback names are served, so a web page cannot reach SubFloor by rebinding its own
    /// domain to 127.0.0.1.
    @Test(arguments: [
        ("127.0.0.1:7355", true), ("localhost:7355", true), ("LOCALHOST", true), ("[::1]:7355", true),
        ("evil.example:7355", false), ("127.0.0.1.evil.example", false), ("", false),
    ])
    func loopbackHosts(host: String, allowed: Bool) {
        #expect(HTTPServer.isLoopbackHost(host) == allowed)
    }

    @Test func noHostIsRefused() {
        #expect(!HTTPServer.isLoopbackHost(nil))
    }
}

struct LinuxSettingsTests {
    @Test func oldOrPartialFilesLoad() throws {
        let s = try JSONDecoder().decode(LinuxSettings.self, from: Data(#"{"mode":"am","fftSize":3000,"volume":7,"source":"nonsense"}"#.utf8))
        #expect(s.mode == .am)
        #expect(s.bandwidthHz == DemodMode.am.defaultBandwidth)
        #expect(s.fftSize == 8192)
        #expect(s.volume == 1)
        #expect(s.source == .sdrplay)
    }

    @Test func roundTrips() throws {
        var s = LinuxSettings()
        s.source = .demo
        s.vfoHz = 7_074_000
        s.fftSize = 16_384
        let back = try JSONDecoder().decode(LinuxSettings.self, from: JSONEncoder().encode(s))
        #expect(back == s)
    }
}
