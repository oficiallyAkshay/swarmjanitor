// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "SwarmJanitor",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "swarmjanitor-spotlight-helper", targets: ["swarmjanitor-spotlight-helper"]),
        .executable(name: "swarmjanitor-probe", targets: ["swarmjanitor-probe"]),
    ],
    targets: [
        // Logic only: Foundation and Security, no AppKit, no SwiftUI. Copied from Virama (MIT).
        .target(name: "SwarmJanitorCore"),
        // The launch daemon that adds code folders to Spotlight's exclusions. Foundation only.
        .executableTarget(name: "swarmjanitor-spotlight-helper", dependencies: ["SwarmJanitorCore"], path: "Sources/SpotlightHelper"),
        // The engine's kernel reader: memory pressure and the process list by system calls, started once.
        .executableTarget(name: "swarmjanitor-probe", dependencies: ["SwarmJanitorCore"], path: "Sources/Probe"),
        .testTarget(name: "SwarmJanitorCoreTests", dependencies: ["SwarmJanitorCore"]),
    ]
)
