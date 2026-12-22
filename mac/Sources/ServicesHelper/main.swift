import Foundation
import os
import SwarmJanitorCore

// "Swarm Janitor - Pause unused Apple services": the launch daemon inside the Swarm Janitor app. launchd starts it as
// root when the Swarm Janitor app calls its Mach service; it takes calls only from the Swarm Janitor app signed by the
// same team. It runs `launchctl` on the system daemons in Services.system and on nothing else.

let log = Logger(subsystem: Services.label, category: "helper")

final class Helper: NSObject, ServicesHelping {
    let lock = NSLock()

    private func apply(_ labels: [String], off: Bool, reply: ([String], String?) -> Void) {
        lock.lock()
        defer { lock.unlock() }
        var done: [String] = []
        var failed: String?
        for label in labels.prefix(50) {
            guard let commands = Services.commands(off: off, label: label) else {
                log.notice("refused \(label, privacy: .public): not on the list")
                continue
            }
            var ok = true
            for argv in commands {
                let p = Process()
                p.executableURL = URL(fileURLWithPath: argv[0])
                p.arguments = Array(argv.dropFirst())
                do {
                    try p.run()
                    p.waitUntilExit()
                    // A kill of a daemon that is not running fails, and that is no fault.
                    if p.terminationStatus != 0 && argv[1] != "kill" { ok = false }
                } catch {
                    ok = false
                }
            }
            if ok { done.append(label) } else { failed = "launchctl failed for \(label)" }
            log.notice("\(off ? "off" : "on", privacy: .public) \(label, privacy: .public): \(ok ? "done" : "failed", privacy: .public)")
        }
        reply(done, failed)
    }

    func off(_ labels: [String], reply: @escaping ([String], String?) -> Void) { apply(labels, off: true, reply: reply) }
    func on(_ labels: [String], reply: @escaping ([String], String?) -> Void) { apply(labels, off: false, reply: reply) }
}

final class Door: NSObject, NSXPCListenerDelegate {
    // The same caller as the Spotlight helper: the Swarm Janitor app, signed by this helper's team.
    let requirement = Spotlight.callerRequirement(team: Spotlight.ownTeam())

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        guard let requirement else {
            log.error("refused a caller: this helper has no team signature, so no caller can be proven to be Swarm Janitor")
            return false
        }
        connection.setCodeSigningRequirement(requirement)
        guard connection.effectiveUserIdentifier != 0 else { return false }
        connection.exportedInterface = NSXPCInterface(with: ServicesHelping.self)
        connection.exportedObject = Helper()
        connection.resume()
        return true
    }
}

let door = Door()
let listener = NSXPCListener(machServiceName: Services.label)
listener.delegate = door
listener.resume()
RunLoop.main.run()
