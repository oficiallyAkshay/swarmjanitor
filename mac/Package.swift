// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "SwarmJanitor",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "swarmjanitor-spotlight-helper", targets: ["swarmjanitor-spotlight-helper"]),
        .executable(name: "swarmjanitor-probe", targets: ["swarmjanitor-probe"]),
        .executable(name: "swarmjanitor-app", targets: ["swarmjanitor-app"]),
        .executable(name: "swarmjanitor-services-helper", targets: ["swarmjanitor-services-helper"]),
    ],
    targets: [
        // Logic only: Foundation and Security, no AppKit, no SwiftUI. Copied from Virama (MIT).
        .target(name: "SwarmJanitorCore"),
        // The launch daemon that adds code folders to Spotlight's exclusions. Foundation only.
        .executableTarget(name: "swarmjanitor-spotlight-helper", dependencies: ["SwarmJanitorCore"], path: "Sources/SpotlightHelper"),
        // The engine's kernel reader: memory pressure and the process list by system calls, started once.
        .executableTarget(name: "swarmjanitor-probe", dependencies: ["SwarmJanitorCore"], path: "Sources/Probe"),
        // The launch daemon that pauses or switches off the few system daemons of the services guard. Foundation only.
        .executableTarget(name: "swarmjanitor-services-helper", dependencies: ["SwarmJanitorCore"], path: "Sources/ServicesHelper"),
        // The menu bar item and its small window, and the program the engine starts with a command flag. Bundled as
        // Contents/MacOS/Swarm Janitor.
        .executableTarget(name: "swarmjanitor-app", dependencies: ["SwarmJanitorCore"], path: "Sources/App"),
        .testTarget(name: "SwarmJanitorCoreTests", dependencies: ["SwarmJanitorCore"]),
    ]
)
