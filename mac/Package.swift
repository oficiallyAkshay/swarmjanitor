// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "SwarmJanitor",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "swarmjanitor-spotlight-helper", targets: ["swarmjanitor-spotlight-helper"]),
    ],
    targets: [
        // Logic only: Foundation and Security, no AppKit, no SwiftUI. Copied from Virama (MIT).
        .target(name: "SwarmJanitorCore"),
        // The launch daemon that adds code folders to Spotlight's exclusions. Foundation only.
        .executableTarget(name: "swarmjanitor-spotlight-helper", dependencies: ["SwarmJanitorCore"], path: "Sources/SpotlightHelper"),
        .testTarget(name: "SwarmJanitorCoreTests", dependencies: ["SwarmJanitorCore"]),
    ]
)
