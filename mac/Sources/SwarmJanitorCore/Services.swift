import Foundation

// The services guard's named admin helper. The engine (src/services.mjs) pauses and switches off this user's unused
// Apple services itself; the few system daemons in `system` need root, so it hands their labels to this launch daemon
// inside the Swarm Janitor app. The helper takes only these labels and runs only `launchctl` on them: it never needs
// System Integrity Protection off. Its rules live here, Foundation only, so they are tested without root.

public enum Services {
    /// The helper's launchd label, its Mach service, and its plist in Contents/Library/LaunchDaemons.
    public static let label = "io.github.swarmjanitor.services"
    public static let plistName = "io.github.swarmjanitor.services.plist"
    /// The name macOS shows. A file name cannot hold a colon, so the executable uses a dash.
    public static let name = "Swarm Janitor: Pause unused Apple services"
    public static let executable = "Swarm Janitor - Pause unused Apple services"
    static let launchctl = "/bin/launchctl"

    public enum How: String, Sendable { case off, pause }

    /// The system daemons, the same list as the `system: true` rows of src/services.mjs.
    public static let system: [(label: String, how: How)] = [
        ("com.apple.SubmitDiagInfo", .off),
        ("com.apple.analyticsd", .pause),
        ("com.apple.contextstored", .pause),
    ]

    /// The commands that switch one label off (`off: true`) or back on; nil for a label the helper refuses.
    /// off: disabled so launchd starts it no more, and the running one ended. pause: stopped, then continued.
    public static func commands(off: Bool, label: String) -> [[String]]? {
        guard let how = system.first(where: { $0.label == label })?.how else { return nil }
        let target = "system/\(label)"
        switch (how, off) {
        case (.off, true): return [[launchctl, "disable", target], [launchctl, "kill", "SIGKILL", target]]
        case (.off, false): return [[launchctl, "enable", target]]
        case (.pause, true): return [[launchctl, "kill", "SIGSTOP", target]]
        case (.pause, false): return [[launchctl, "kill", "SIGCONT", target]]
        }
    }
}

/// The helper's one door. Each call names labels; the helper checks every one against `Services.commands`.
@objc public protocol ServicesHelping {
    /// Switches each allowed label off or pauses it. Replies with the labels done and, when one failed, why.
    func off(_ labels: [String], reply: @escaping ([String], String?) -> Void)
    /// Switches each allowed label back on or continues it. Replies with the labels done and, when one failed, why.
    func on(_ labels: [String], reply: @escaping ([String], String?) -> Void)
}
