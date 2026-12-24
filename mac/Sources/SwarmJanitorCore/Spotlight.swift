import Foundation
import Security

// Spotlight exclusions through a named, signed helper. The helper is a launch daemon inside the Swarm Janitor app, registered
// with SMAppService, so macOS names it, asks once in System Settings, and lists it in Login Items, where the person
// can turn it off. It adds folders under the caller's home folder to Spotlight's exclusions and removes only the ones
// it added. Its rules live here, Foundation and Security only, so they are tested without root.

public enum Spotlight {
    /// The helper's launchd label, its Mach service, and its plist in Contents/Library/LaunchDaemons.
    public static let label = "io.github.swarmjanitor.spotlight"
    public static let plistName = "io.github.swarmjanitor.spotlight.plist"
    /// The name macOS shows. A file name cannot hold a colon, so the executable uses a dash.
    public static let name = "Swarm Janitor: Exclude code folders from Spotlight"
    public static let executable = "Swarm Janitor - Exclude code folders from Spotlight"
    /// Only the Swarm Janitor app may call the helper.
    public static let appIdentifier = "io.github.swarmjanitor.app"
    /// Spotlight's own list of excluded folders, on the data volume.
    public static let volumeConfiguration = "/System/Volumes/Data/.Spotlight-V100/VolumeConfiguration.plist"
    /// The helper's record of the folders it added, so the undo removes those and nothing else.
    public static let record = "/Library/Application Support/swarmjanitor/spotlight-added.plist"
    /// System Settings, Spotlight: its Search Privacy list.
    public static let settingsURL = "x-apple.systempreferences:com.apple.Spotlight-Settings.extension"

    /// The code requirement the app sets on its connection: the helper, signed by the same team as the app.
    public static func helperRequirement(team: String?) -> String? {
        guard let team, !team.isEmpty, team.allSatisfy({ $0.isLetter || $0.isNumber }) else { return nil }
        return "anchor apple generic and identifier \"\(label)\" and certificate leaf[subject.OU] = \"\(team)\""
    }

    /// The team of the running code's signature; nil for an ad hoc build.
    public static func ownTeam() -> String? {
        var code: SecCode?
        var staticCode: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess, let staticCode,
              SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let dict = info as? [String: Any] else { return nil }
        return dict[kSecCodeInfoTeamIdentifier as String] as? String
    }

    /// The query that matches every item Spotlight holds; a folder it returns none for is not indexed.
    public static let everyItem = "kMDItemContentTypeTree == \"public.item\""

    /// The code requirement the helper sets on every connection: the Swarm Janitor app, signed by the same team as the
    /// helper. With no team (an ad hoc build) there is no requirement that proves Swarm Janitor, so the helper takes no call.
    public static func callerRequirement(team: String?) -> String? {
        guard let team, !team.isEmpty, team.allSatisfy({ $0.isLetter || $0.isNumber }) else { return nil }
        return "anchor apple generic and identifier \"\(appIdentifier)\" and certificate leaf[subject.OU] = \"\(team)\""
    }

    /// Why a folder is refused, or nil when the helper may add it: an absolute, real path to a folder the caller
    /// owns, under the caller's home folder and never the home folder itself.
    public static func refusal(_ folder: String, home: String, uid: UInt32, fs: FileFacts) -> String? {
        guard folder.hasPrefix("/"), !folder.contains("\n"), !folder.hasSuffix("/") else { return "not a full path" }
        let base = home.hasSuffix("/") ? String(home.dropLast()) : home
        guard folder.hasPrefix(base + "/") else { return "not under the home folder" }
        guard fs.realPath(folder) == folder else { return "not a real path" }
        guard fs.isFolder(folder) else { return "not a folder" }
        guard fs.owner(folder) == uid else { return "not yours" }
        return nil
    }

    /// The exclusions in a VolumeConfiguration.plist, without a trailing slash.
    public static func exclusions(_ data: Data) throws -> [String] {
        let object = try PropertyListSerialization.propertyList(from: data, format: nil)
        guard let dict = object as? [String: Any] else { throw ListError.unreadable }
        return ((dict["Exclusions"] as? [String]) ?? []).map { $0.count > 1 && $0.hasSuffix("/") ? String($0.dropLast()) : $0 }
    }

    /// The list with each folder not yet in it appended, in the file's own format, and the folders added.
    public static func adding(_ folders: [String], to data: Data) throws -> (data: Data, added: [String]) {
        var format = PropertyListSerialization.PropertyListFormat.binary
        guard var dict = try PropertyListSerialization.propertyList(from: data, format: &format) as? [String: Any] else { throw ListError.unreadable }
        let have = Set(try exclusions(data))
        var list = (dict["Exclusions"] as? [String]) ?? []
        var added: [String] = []
        for folder in folders where !have.contains(folder) && !added.contains(folder) {
            list.append(folder)
            added.append(folder)
        }
        dict["Exclusions"] = list
        return (try PropertyListSerialization.data(fromPropertyList: dict, format: format, options: 0), added)
    }

    /// The list without the given folders, and the ones removed. Every other exclusion stays.
    public static func removing(_ folders: [String], from data: Data) throws -> (data: Data, removed: [String]) {
        var format = PropertyListSerialization.PropertyListFormat.binary
        guard var dict = try PropertyListSerialization.propertyList(from: data, format: &format) as? [String: Any] else { throw ListError.unreadable }
        let drop = Set(folders)
        let list = (dict["Exclusions"] as? [String]) ?? []
        let norm = { (s: String) in s.count > 1 && s.hasSuffix("/") ? String(s.dropLast()) : s }
        let removed = list.map(norm).filter { drop.contains($0) }
        dict["Exclusions"] = list.filter { !drop.contains(norm($0)) }
        return (try PropertyListSerialization.data(fromPropertyList: dict, format: format, options: 0), removed)
    }

    public enum ListError: Error { case unreadable }

    /// What the helper needs from the file system, injected so the rules are tested on scratch folders.
    public struct FileFacts: Sendable {
        public var realPath: @Sendable (String) -> String?
        public var isFolder: @Sendable (String) -> Bool
        public var owner: @Sendable (String) -> UInt32?

        public init(realPath: @escaping @Sendable (String) -> String?, isFolder: @escaping @Sendable (String) -> Bool,
                    owner: @escaping @Sendable (String) -> UInt32?) {
            self.realPath = realPath
            self.isFolder = isFolder
            self.owner = owner
        }

        public static let live = FileFacts(
            realPath: { path in
                guard let r = realpath(path, nil) else { return nil }
                defer { free(r) }
                return String(cString: r)
            },
            isFolder: { path in
                var dir: ObjCBool = false
                return FileManager.default.fileExists(atPath: path, isDirectory: &dir) && dir.boolValue
            },
            owner: { path in
                var st = stat()
                return lstat(path, &st) == 0 ? st.st_uid : nil
            })
    }
}

/// The helper's one door. Each call names folders; the helper checks every one against `Spotlight.refusal`.
@objc public protocol SpotlightHelping {
    /// Adds each allowed folder that is not in the list yet. Replies with the folders added and, when the list
    /// could not be changed, why.
    func add(_ folders: [String], reply: @escaping ([String], String?) -> Void)
    /// The exclusions under the caller's home folder, read as root: Spotlight's list is not readable without it.
    func list(reply: @escaping ([String], String?) -> Void)
    /// Removes the folders this helper added for the caller, and its record. Replies with the folders removed.
    func undo(reply: @escaping ([String], String?) -> Void)
    /// Restarts fseventsd (`killall fseventsd`; launchd starts it again). Replies with why it could not, or nil.
    func restartFseventsd(reply: @escaping (String?) -> Void)
}

/// What the Spotlight part of the app shows, worked out from what it knows.
public struct SpotlightStatus: Equatable, Sendable {
    public enum Mode: String, Sendable { case off, helper, manual }

    public var mode: Mode
    /// The folders Swarm Janitor would keep out of Spotlight.
    public var wanted: [String]
    /// Of those, the ones Spotlight's own list holds (helper mode) or that Spotlight returns nothing for (manual).
    public var excluded: Set<String>

    public init(mode: Mode, wanted: [String], excluded: Set<String>) {
        self.mode = mode
        self.wanted = wanted
        self.excluded = excluded
    }

    public var missing: [String] { return wanted.filter { !excluded.contains($0) } }

    /// "3 folders excluded from Spotlight".
    public var summary: String {
        let n = wanted.filter { excluded.contains($0) }.count
        return "\(n) folder\(n == 1 ? "" : "s") excluded from Spotlight"
    }

    /// The menu bar warning of the manual mode: a code folder Spotlight still reads.
    public var warning: String? {
        guard mode == .manual, let first = missing.first else { return nil }
        let name = (first as NSString).lastPathComponent
        return missing.count == 1 ? "Spotlight still indexes \(name)" : "Spotlight still indexes \(name) and \(missing.count - 1) more"
    }

    /// A path with the home folder as ~.
    public static func short(_ path: String, home: String) -> String {
        return path.hasPrefix(home + "/") ? "~" + path.dropFirst(home.count) : path
    }
}
