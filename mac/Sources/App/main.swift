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
    let post: ApiPoster
    if madeUp {
        get = { path in
            if path == ScorecardView.path { return ScorecardView.madeUp }
            if path.hasPrefix("/v1/items?group="), let group = path.split(separator: "=").last { return ItemGroups.madeUp[String(group)] }
            return Dashboard.madeUp(path)
        }
        post = { path in path == Dashboard.runPath ? (202, Dashboard.madeUpRun) : nil }
    } else {
        get = { path in UnixSocket.get(socket: socket, path) }
        post = { path in UnixSocket.post(socket: socket, path) }
    }
    let bar = MenuBar(get: get, post: post)
    withExtendedLifetime(bar) { app.run() }
}
