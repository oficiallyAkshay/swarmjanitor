import Foundation

// What the app's program does when the engine starts it with a command flag (src/spotlight.mjs, src/fseventsd.mjs and
// src/services.mjs name the same flags). A flag passes one request to the app's named helper and exits: no window, no
// prompt, and exit 69 when the helper is off. Foundation only, so the rules are tested with no helper and no root.

public enum HelperRequest: Equatable, Sendable {
    case spotlightAdd([String])
    case servicesOff([String])
    case servicesOn([String])
    case fseventsdRestart
}

public enum AppLaunch: Equatable, Sendable {
    /// A flag run: pass the request and exit.
    case request(HelperRequest)
    /// No flag: the menu bar item and its window.
    case window
}

public enum HelperOutcome: Equatable, Sendable {
    case done
    /// The helper is not registered, not allowed in System Settings, or not answering.
    case off
    case failed
}

/// The one door to the helper, injected: the app uses its XPC connections, the tests a fake.
public protocol HelperPort {
    func send(_ request: HelperRequest) -> HelperOutcome
}

public enum AppFlags {
    public static let spotlightAdd = "--spotlight-add"
    public static let servicesOff = "--services-off"
    public static let servicesOn = "--services-on"
    public static let fseventsdRestart = "--fseventsd-restart"
    /// EX_UNAVAILABLE: the helper is off.
    public static let helperOff: Int32 = 69

    /// The launch the arguments ask for (the program's own name is not among them).
    public static func parse(_ arguments: [String]) -> AppLaunch {
        guard let flag = arguments.first else { return .window }
        let rest = Array(arguments.dropFirst())
        switch flag {
        case spotlightAdd: return .request(.spotlightAdd(rest))
        case servicesOff: return .request(.servicesOff(rest))
        case servicesOn: return .request(.servicesOn(rest))
        case fseventsdRestart: return .request(.fseventsdRestart)
        default: return .window
        }
    }

    /// The exit code of a flag run. A request with nothing to name asks the helper nothing and succeeds.
    public static func run(_ request: HelperRequest, via port: HelperPort) -> Int32 {
        switch request {
        case .spotlightAdd(let names), .servicesOff(let names), .servicesOn(let names):
            if names.isEmpty { return 0 }
        case .fseventsdRestart:
            break
        }
        switch port.send(request) {
        case .done: return 0
        case .off: return helperOff
        case .failed: return 1
        }
    }
}
