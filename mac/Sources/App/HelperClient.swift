import Foundation
import ServiceManagement
import SwarmJanitorCore

// The app's end of its two named helpers (Spotlight and the services guard), over their Mach services. It never
// registers a helper and never shows a prompt: a helper that is not on (not registered, not allowed in System Settings,
// or not answering) is `.off`.

final class Box<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: T
    init(_ value: T) { stored = value }
    var value: T {
        get { lock.lock(); defer { lock.unlock() }; return stored }
        set { lock.lock(); defer { lock.unlock() }; stored = newValue }
    }
}

struct XPCHelperPort: HelperPort {
    func send(_ request: HelperRequest) -> HelperOutcome {
        switch request {
        case .spotlightAdd(let folders):
            return call(label: Spotlight.label, plist: Spotlight.plistName, protocol: SpotlightHelping.self) { (proxy: SpotlightHelping, done) in
                proxy.add(folders) { _, why in done(why == nil ? .done : .failed) }
            }
        case .fseventsdRestart:
            return call(label: Spotlight.label, plist: Spotlight.plistName, protocol: SpotlightHelping.self) { (proxy: SpotlightHelping, done) in
                proxy.restartFseventsd { why in done(why == nil ? .done : .failed) }
            }
        case .servicesOff(let labels):
            return call(label: Services.label, plist: Services.plistName, protocol: ServicesHelping.self) { (proxy: ServicesHelping, done) in
                proxy.off(labels) { _, why in done(why == nil ? .done : .failed) }
            }
        case .servicesOn(let labels):
            return call(label: Services.label, plist: Services.plistName, protocol: ServicesHelping.self) { (proxy: ServicesHelping, done) in
                proxy.on(labels) { _, why in done(why == nil ? .done : .failed) }
            }
        }
    }

    private func call<P>(label: String, plist: String, protocol proto: Protocol, _ ask: (P, @escaping (HelperOutcome) -> Void) -> Void) -> HelperOutcome {
        guard SMAppService.daemon(plistName: plist).status == .enabled,
              let requirement = Spotlight.helperRequirement(team: Spotlight.ownTeam()) else { return .off }
        let connection = NSXPCConnection(machServiceName: label, options: .privileged)
        connection.remoteObjectInterface = NSXPCInterface(with: proto)
        connection.setCodeSigningRequirement(requirement.replacingOccurrences(of: "identifier \"\(Spotlight.label)\"", with: "identifier \"\(label)\""))
        connection.resume()
        defer { connection.invalidate() }
        let result = Box<HelperOutcome?>(nil)
        let gate = DispatchSemaphore(value: 0)
        let finish: (HelperOutcome) -> Void = { outcome in
            if result.value == nil { result.value = outcome; gate.signal() }
        }
        guard let proxy = connection.remoteObjectProxyWithErrorHandler({ _ in finish(.off) }) as? P else { return .off }
        ask(proxy, finish)
        return gate.wait(timeout: .now() + 60) == .success ? (result.value ?? .failed) : .failed
    }
}
