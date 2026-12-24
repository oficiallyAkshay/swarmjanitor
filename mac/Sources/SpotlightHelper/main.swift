import Foundation
import os
import SwarmJanitorCore

// "Swarm Janitor - Exclude code folders from Spotlight": the launch daemon inside the Swarm Janitor app. launchd starts it as root
// when the Swarm Janitor app calls its Mach service; it takes calls only from the Swarm Janitor app signed by the same team.
// It can restart fseventsd (killall fseventsd), add folders under the caller's home folder to Spotlight's exclusions, read that list, and remove the
// folders it added. It runs no other command than restarting Spotlight's server after a change and restarting fseventsd.

let log = Logger(subsystem: Spotlight.label, category: "helper")

final class Helper: NSObject, SpotlightHelping {
    let uid: UInt32
    let home: String
    let lock = NSLock()

    init(uid: UInt32, home: String) {
        self.uid = uid
        self.home = home
    }

    private func read() throws -> Data {
        return try Data(contentsOf: URL(fileURLWithPath: Spotlight.volumeConfiguration))
    }

    private func write(_ data: Data) throws {
        try data.write(to: URL(fileURLWithPath: Spotlight.volumeConfiguration), options: .atomic)
        // Spotlight's server reads the list when it starts; launchd starts it again at once.
        let restart = Process()
        restart.executableURL = URL(fileURLWithPath: "/usr/bin/killall")
        restart.arguments = ["mds"]
        try? restart.run()
        restart.waitUntilExit()
    }

    /// The record of the folders added, by user id: the undo removes those and nothing else.
    private func record() -> [String: [String]] {
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: Spotlight.record)),
              let dict = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: [String]] else { return [:] }
        return dict
    }

    private func save(_ record: [String: [String]]) throws {
        let url = URL(fileURLWithPath: Spotlight.record)
        if record.isEmpty {
            try? FileManager.default.removeItem(at: url)
            // rmdir removes the folder only when it is empty.
            rmdir(url.deletingLastPathComponent().path)
            return
        }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o755])
        try PropertyListSerialization.data(fromPropertyList: record, format: .xml, options: 0).write(to: url, options: .atomic)
    }

    private func why(_ error: Error) -> String {
        let text = (error as NSError).localizedDescription
        if (error as NSError).code == NSFileReadNoPermissionError || (error as NSError).code == NSFileWriteNoPermissionError {
            return "macOS refused access to Spotlight's list: give Full Disk Access to \(Spotlight.name)"
        }
        return text
    }

    func add(_ folders: [String], reply: @escaping ([String], String?) -> Void) {
        lock.lock()
        defer { lock.unlock() }
        var allowed: [String] = []
        for folder in folders.prefix(500) {
            if let refusal = Spotlight.refusal(folder, home: home, uid: uid, fs: .live) {
                log.notice("refused \(folder, privacy: .public): \(refusal, privacy: .public)")
            } else {
                allowed.append(folder)
            }
        }
        do {
            let (data, added) = try Spotlight.adding(allowed, to: try read())
            if !added.isEmpty {
                var rec = record()
                rec[String(uid), default: []].append(contentsOf: added)
                try save(rec)
                try write(data)
            }
            for folder in added { log.notice("added \(folder, privacy: .public)") }
            reply(added, nil)
        } catch {
            log.error("add failed: \(self.why(error), privacy: .public)")
            reply([], why(error))
        }
    }

    func list(reply: @escaping ([String], String?) -> Void) {
        do {
            reply(try Spotlight.exclusions(try read()).filter { $0.hasPrefix(home + "/") }, nil)
        } catch {
            reply([], why(error))
        }
    }

    func restartFseventsd(reply: @escaping (String?) -> Void) {
        let restart = Process()
        restart.executableURL = URL(fileURLWithPath: "/usr/bin/killall")
        restart.arguments = ["fseventsd"]
        do {
            try restart.run()
            restart.waitUntilExit()
            log.notice("restarted fseventsd")
            reply(restart.terminationStatus == 0 ? nil : "killall exited \(restart.terminationStatus)")
        } catch {
            reply(why(error))
        }
    }

    func undo(reply: @escaping ([String], String?) -> Void) {
        lock.lock()
        defer { lock.unlock() }
        var rec = record()
        let mine = rec[String(uid)] ?? []
        do {
            if !mine.isEmpty {
                let (data, removed) = try Spotlight.removing(mine, from: try read())
                if !removed.isEmpty { try write(data) }
                for folder in removed { log.notice("removed \(folder, privacy: .public)") }
                rec[String(uid)] = nil
                try save(rec)
                reply(removed, nil)
            } else {
                try save(rec)
                reply([], nil)
            }
        } catch {
            log.error("undo failed: \(self.why(error), privacy: .public)")
            reply([], why(error))
        }
    }
}

final class Door: NSObject, NSXPCListenerDelegate {
    let requirement = Spotlight.callerRequirement(team: Spotlight.ownTeam())

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        guard let requirement else {
            log.error("refused a caller: this helper has no team signature, so no caller can be proven to be Swarm Janitor")
            return false
        }
        // macOS checks the caller's signature on every message, not once, so a swapped process is refused too.
        connection.setCodeSigningRequirement(requirement)
        let uid = connection.effectiveUserIdentifier
        guard uid != 0, let pw = getpwuid(uid), let dir = pw.pointee.pw_dir,
              let home = Spotlight.FileFacts.live.realPath(String(cString: dir)) else { return false }
        connection.exportedInterface = NSXPCInterface(with: SpotlightHelping.self)
        connection.exportedObject = Helper(uid: uid, home: home)
        connection.resume()
        return true
    }
}

let door = Door()
let listener = NSXPCListener(machServiceName: Spotlight.label)
listener.delegate = door
listener.resume()
RunLoop.main.run()
