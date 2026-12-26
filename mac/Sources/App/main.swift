import AppKit
import Foundation
import SwarmJanitorCore

// "Swarm Janitor": the Mac app. Started with a command flag by the engine, it passes one request to its named helper
// and exits (no window, no prompt; 69 when the helper is off). Started with none, it is a menu bar item with a small
// window and no Dock icon.

if case .request(let request) = AppFlags.parse(Array(CommandLine.arguments.dropFirst())) {
    exit(AppFlags.run(request, via: XPCHelperPort()))
}

let settings = ProcessInfo.processInfo.environment["SWARMJANITOR_DIR"] ?? (NSHomeDirectory() + "/.swarmjanitor")
let socket = settings + "/" + Dashboard.socketName
// SWARMJANITOR_MADE_UP=1 runs the window on made-up answers of the contract, with no engine there.
let madeUp = ProcessInfo.processInfo.environment["SWARMJANITOR_MADE_UP"] == "1"

MainActor.assumeIsolated {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let get: ApiTransport
    if madeUp {
        get = { path in
            if path == Dashboard.statePath { return Dashboard.madeUpState }
            if path == ScorecardView.path { return ScorecardView.madeUp }
            if let group = ItemGroups.madeUp.keys.first(where: { path == ItemGroups.path($0) }) { return ItemGroups.madeUp[group] }
            if path.hasPrefix(Distribution.clearedPath) { return Distribution.madeUpCleared }
            return SpaceBy.allCases.first { path.hasPrefix("/v1/space?by=\($0.rawValue)&") }.map(SpaceView.madeUp)
        }
    } else {
        get = { path in UnixSocket.get(socket: socket, path) }
    }
    let bar = MenuBar(get: get)
    DashboardWindow.shared.configure(get: get)
    withExtendedLifetime(bar) { app.run() }
}
