import Foundation

/// The colours of the active Omarchy theme, so SubFloor looks like the rest of the desktop and
/// changes with it (Omarchy switches themes by repointing ~/.config/omarchy/current/theme).
///
/// Read, in order of preference, from the theme directory's `colors.toml` (flat `key = "#rrggbb"`
/// lines) and its `alacritty.toml` (`[colors.primary]`, `[colors.normal]`, `[colors.bright]`), which
/// every Omarchy theme ships. Outside Omarchy, or when nothing parses, SubFloor's own dark palette.
struct OmarchyTheme: Equatable, Sendable {
    var name: String
    var background: String
    var foreground: String
    var dim: String
    var accent: String
    var red: String
    var green: String
    var yellow: String
    var surface: String
    var isLight: Bool

    static let fallback = OmarchyTheme(name: "SubFloor", background: "#0b1020", foreground: "#d8e2f0", dim: "#6b7a93",
                                       accent: "#5cd6ff", red: "#ff5c6c", green: "#4ddb78", yellow: "#ffb847",
                                       surface: "#131a2e", isLight: false)

    static var themeDirectory: URL {
        let env = ProcessInfo.processInfo.environment
        if let dir = env["SUBFLOOR_THEME_DIR"], !dir.isEmpty { return URL(fileURLWithPath: dir) }
        let config = env["XDG_CONFIG_HOME"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
            ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".config")
        return config.appendingPathComponent("omarchy/current/theme")
    }

    /// The theme directory's resolved path and the modification times of the files read: when this
    /// changes, the theme is read again.
    static func fingerprint() -> String {
        let dir = themeDirectory
        let resolved = (try? FileManager.default.destinationOfSymbolicLink(atPath: dir.path)) ?? dir.resolvingSymlinksInPath().path
        let times = ["colors.toml", "alacritty.toml"].map { file -> String in
            let date = (try? FileManager.default.attributesOfItem(atPath: dir.appendingPathComponent(file).path)[.modificationDate]) as? Date
            return "\(date?.timeIntervalSince1970 ?? 0)"
        }
        return ([resolved] + times).joined(separator: "|")
    }

    static func load() -> OmarchyTheme {
        let dir = themeDirectory
        var colors: [String: String] = [:]
        for file in ["alacritty.toml", "colors.toml"] {
            if let text = try? String(contentsOf: dir.appendingPathComponent(file), encoding: .utf8) {
                colors.merge(parse(text)) { _, new in new }
            }
        }
        guard let bg = colors["primary.background"] ?? colors["background"],
              let fg = colors["primary.foreground"] ?? colors["foreground"] else { return .fallback }
        let resolved = dir.resolvingSymlinksInPath().lastPathComponent
        let light = luminance(bg) > 0.5
        func pick(_ keys: String..., or fallback: String) -> String {
            for k in keys { if let c = colors[k] { return c } }
            return fallback
        }
        return OmarchyTheme(
            name: resolved.isEmpty ? "Omarchy" : resolved,
            background: bg,
            foreground: fg,
            dim: pick("bright.black", "color8", "dim", or: mix(fg, bg, 0.5)),
            accent: pick("accent", "normal.blue", "color4", "bright.blue", or: fallback.accent),
            red: pick("normal.red", "color1", or: fallback.red),
            green: pick("normal.green", "color2", or: fallback.green),
            yellow: pick("normal.yellow", "color3", or: fallback.yellow),
            surface: mix(bg, fg, light ? 0.06 : 0.07),
            isLight: light)
    }

    /// `[section]` + `key = "#hex"` (or `'0xhex'`) → "section.key" (the last section part only, so
    /// `[colors.primary]` gives "primary.background") and the bare key.
    static func parse(_ text: String) -> [String: String] {
        var out: [String: String] = [:]
        var section = ""
        for raw in text.split(whereSeparator: \.isNewline) {
            let trimmed = raw.trimmingCharacters(in: .whitespaces)
            if trimmed.hasPrefix("#") { continue }
            if trimmed.hasPrefix("[") {
                section = trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "[] ")).split(separator: ".").last.map(String.init) ?? ""
                continue
            }
            // The value is quoted, and may itself contain '#', so split on '=' in the raw line.
            guard let eq = raw.firstIndex(of: "=") else { continue }
            let key = raw[..<eq].trimmingCharacters(in: .whitespaces)
            let value = raw[raw.index(after: eq)...].trimmingCharacters(in: CharacterSet(charactersIn: " \t\"'"))
            guard let hex = normalizeHex(value) else { continue }
            out[key] = hex
            if !section.isEmpty { out["\(section).\(key)"] = hex }
        }
        return out
    }

    static func normalizeHex(_ value: String) -> String? {
        var v = value.split(separator: " ").first.map(String.init) ?? value
        v = v.trimmingCharacters(in: CharacterSet(charactersIn: "\"',"))
        if v.hasPrefix("0x") || v.hasPrefix("0X") { v = "#" + v.dropFirst(2) }
        guard v.hasPrefix("#") else { return nil }
        let digits = v.dropFirst()
        guard digits.count == 6 || digits.count == 8, digits.allSatisfy(\.isHexDigit) else { return nil }
        return "#" + digits.prefix(6).lowercased()
    }

    private static func rgb(_ hex: String) -> (Double, Double, Double) {
        let v = Int(hex.dropFirst(), radix: 16) ?? 0
        return (Double((v >> 16) & 255) / 255, Double((v >> 8) & 255) / 255, Double(v & 255) / 255)
    }

    static func luminance(_ hex: String) -> Double {
        let (r, g, b) = rgb(hex)
        return 0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// `a` moved `t` of the way towards `b`.
    static func mix(_ a: String, _ b: String, _ t: Double) -> String {
        let (r1, g1, b1) = rgb(a), (r2, g2, b2) = rgb(b)
        func c(_ x: Double, _ y: Double) -> Int { Int(((x + (y - x) * t) * 255).rounded()) }
        return String(format: "#%02x%02x%02x", c(r1, r2), c(g1, g2), c(b1, b2))
    }

    var json: [String: Any] {
        ["name": name, "background": background, "foreground": foreground, "dim": dim, "accent": accent,
         "red": red, "green": green, "yellow": yellow, "surface": surface, "light": isLight]
    }
}
