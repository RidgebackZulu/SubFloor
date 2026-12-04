// swift-tools-version: 6.0
import PackageDescription
import Foundation

let sdrplayLinker: [LinkerSetting] = [
    .unsafeFlags(["-L/usr/local/lib", "-Xlinker", "-rpath", "-Xlinker", "/usr/local/lib"])
]
/// `swift run` has no app bundle: the executable carries its Info.plist (the Bluetooth usage text
/// macOS requires before SubFloor may look for the dial) in a section of its own.
let embeddedInfoPlist: [LinkerSetting] = [
    .unsafeFlags(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist",
                  "-Xlinker", "\(Context.packageDirectory)/Sources/SubFloor/Info.plist"])
]
let fastMath: [SwiftSetting] = [.unsafeFlags(["-Ounchecked"], .when(configuration: .release))]
/// Vendored ft8_lib (see Sources/CFT8/VENDORED.md): its sources include each other by root-relative
/// paths (<ft8/decode.h>), and its monitor logs to stderr unless LOG_PRINTF is defined.
let cft8Settings: [CSetting] = [
    .headerSearchPath("."),
    .define("LOG_PRINTF(...)", to: "((void)0)"),
    .unsafeFlags(["-O2"]),
]

#if os(Linux)
/// Linux (Omarchy, Arch and friends): Apple's Accelerate and simd are stood in for by the
/// `LinuxShims` targets, which keep their module names so the shared sources build unchanged; the
/// macOS app (SwiftUI, Metal, AVFoundation) is replaced by `subfloor`, a native engine with a web UI
/// (Sources/SubFloorLinux). SDRplay support is built only when the SDRplay API's header is installed;
/// without it `subfloor` runs on the demo signal and IQ files.
let isLinux = true
let hasSDRplay = FileManager.default.fileExists(atPath: "/usr/local/include/sdrplay_api.h")
let shims: [Target.Dependency] = ["Accelerate", "simd"]
#else
let isLinux = false
let hasSDRplay = true
let shims: [Target.Dependency] = []
#endif

var targets: [Target] = [
    .target(name: "DSPCore", dependencies: shims, swiftSettings: fastMath),
    .target(name: "CFT8", path: "Sources/CFT8", cSettings: cft8Settings),
    .target(name: "Modems", dependencies: ["DSPCore", "CFT8"] + shims),
    .target(name: "SubFloorCore", dependencies: ["DSPCore"]),
    /// Signal ID: measures and names a signal from its IQ (pure, no AppKit).
    .target(name: "SignalID", dependencies: ["DSPCore"] + shims, swiftSettings: fastMath),
    .target(name: "Recording", dependencies: shims, swiftSettings: fastMath),
    .target(name: "Transcription", dependencies: isLinux ? ["Recording"] : []),
    /// Scheduler model: schedules, their run windows and the clock maths (pure, no AppKit).
    .target(name: "Scheduling", resources: [.copy("Resources")]),
    /// Command-line tool: replays an IQ capture through the receiver and the auto-record trigger.
    .executableTarget(name: "AutoRecordReplay", dependencies: ["DSPCore", "Recording"] + shims, swiftSettings: fastMath),
    .testTarget(name: "DSPCoreTests", dependencies: ["DSPCore"] + shims),
    .testTarget(name: "ModemsTests", dependencies: ["Modems", "DSPCore"]),
    .testTarget(name: "SubFloorCoreTests", dependencies: ["SubFloorCore", "DSPCore"]),
    .testTarget(name: "RecordingTests", dependencies: ["Recording", "DSPCore"]),
    .testTarget(name: "SignalIDTests", dependencies: ["SignalID", "DSPCore"] + shims, resources: [.copy("Fixtures")]),
    .testTarget(name: "TranscriptionTests", dependencies: ["Transcription"], resources: [.copy("Fixtures")]),
    .testTarget(name: "SchedulingTests", dependencies: ["Scheduling"], resources: [.copy("Fixtures")]),
]

if hasSDRplay {
    targets += [
        .systemLibrary(name: "CSDRplay", path: "Sources/CSDRplay"),
        .target(name: "SDRplayKit", dependencies: ["CSDRplay", "DSPCore"] + shims, linkerSettings: sdrplayLinker),
        .testTarget(name: "SDRplayKitTests", dependencies: ["SDRplayKit", "CSDRplay"], linkerSettings: sdrplayLinker),
    ]
}

var products: [Product] = []

if isLinux {
    targets += [
        .target(name: "Accelerate", path: "Sources/LinuxShims/Accelerate",
                cSettings: [.unsafeFlags(["-O3"])], linkerSettings: [.linkedLibrary("m")]),
        .target(name: "simd", path: "Sources/LinuxShims/simd"),
        /// PulseAudio/PipeWire playback, loaded at run time (libpulse-simple), so the build needs no audio headers.
        .target(name: "CPulse", path: "Sources/LinuxShims/CPulse", linkerSettings: [.linkedLibrary("dl")]),
        .executableTarget(
            name: "SubFloorLinux",
            dependencies: ["DSPCore", "SubFloorCore", "Modems", "Recording", "SignalID", "CPulse"]
                + (hasSDRplay ? ["SDRplayKit"] : []) + shims,
            resources: [.copy("Web")],
            swiftSettings: fastMath + (hasSDRplay ? [.define("SUBFLOOR_SDRPLAY")] : []),
            linkerSettings: hasSDRplay ? sdrplayLinker : []),
        .testTarget(name: "SubFloorLinuxTests", dependencies: ["SubFloorLinux", "DSPCore"] + shims),
    ]
    products += [.executable(name: "subfloor", targets: ["SubFloorLinux"])]
} else {
    targets += [
        .executableTarget(
            name: "SubFloor",
            dependencies: ["DSPCore", "SubFloorCore", "SDRplayKit", "Modems", "Recording", "Transcription", "SignalID", "Scheduling"],
            exclude: ["Info.plist"],
            resources: [.copy("Resources/AppIcon.png")],
            swiftSettings: fastMath,
            linkerSettings: sdrplayLinker + embeddedInfoPlist),
        /// Command-line tool: runs a recording through the noise reducer to hear and measure it.
        .executableTarget(name: "NRCheck", dependencies: ["DSPCore"], swiftSettings: fastMath),
        .testTarget(name: "SubFloorTests", dependencies: ["SubFloor"], linkerSettings: sdrplayLinker),
    ]
}

let package = Package(
    name: "SubFloor",
    platforms: [.macOS(.v15)],
    products: products,
    targets: targets
)
