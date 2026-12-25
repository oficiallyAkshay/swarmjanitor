import Foundation

// What the menu bar window shows, read from Swarm Janitor's API (docs/api/openapi.json) and nothing else: the app opens
// `api.sock` in the settings folder and never reads the engine's files or logs. The transport is injected, so the
// window runs against made-up answers of the contract with no engine there.

public struct EngineState: Decodable, Equatable, Sendable {
    public struct Engine: Decodable, Equatable, Sendable {
        public var version: String?
        public var rssMb: Double?
        public var cpuPct: Double?
    }
    public struct Disk: Decodable, Equatable, Sendable {
        public var freeBytes: Double?
        public var freePct: Double?
        public var low: Bool
    }
    public struct Memory: Decodable, Equatable, Sendable { public var pressure: String? }
    public struct CPU: Decodable, Equatable, Sendable { public var pct: Double? }

    public var apiVersion: String
    public var cursor: String
    public var verdict: String
    public var engine: Engine
    public var disk: Disk
    public var memory: Memory
    public var cpu: CPU
}

/// A read of the API: the answer's bytes, or nil when nothing answers.
public typealias ApiTransport = @Sendable (_ path: String) -> Data?

public enum Dashboard {
    public static let statePath = "/v1/state"
    public static let socketName = "api.sock"

    public enum Reading: Equatable, Sendable {
        case state(EngineState)
        /// No engine answers on the socket.
        case engineOff
        /// Something answered that is not the contract's state.
        case unreadable
    }

    public static func read(_ get: ApiTransport) -> Reading {
        guard let data = get(statePath) else { return .engineOff }
        guard let state = try? JSONDecoder().decode(EngineState.self, from: data) else { return .unreadable }
        return .state(state)
    }

    /// The headline of the window.
    public static func headline(_ reading: Reading) -> String {
        switch reading {
        case .engineOff: return "Swarm Janitor is not running"
        case .unreadable: return "Swarm Janitor answered something this app does not know"
        case .state(let s): return s.verdict == "hot" ? "Your Mac is hot" : "Your Mac is cool"
        }
    }

    /// One line each for disk, memory and CPU; empty when there is no state.
    public static func lines(_ reading: Reading) -> [String] {
        guard case .state(let s) = reading else { return [] }
        let disk = s.disk.freePct.map { "\(Int($0.rounded())) percent of the disk is free" + (s.disk.low ? " (low)" : "") } ?? "Disk not read"
        let memory = s.memory.pressure.map { "Memory pressure: \($0)" } ?? "Memory not read"
        let cpu = s.cpu.pct.map { "CPU at \(Int($0.rounded())) percent" } ?? "CPU not read"
        return [disk, memory, cpu]
    }

    /// The same answers the contract gives for /v1/state, made up for tests and for a run with no engine.
    public static let madeUpState = Data("""
    {"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-1",
    "engine":{"version":"0.0.0","commit":null,"startedAt":null,"rssMb":41.5,"cpuPct":0.4,"hourPct":0.3},
    "verdict":"cool","disk":{"freeBytes":120000000000,"freePct":31.2,"low":false},"memory":{"pressure":"normal"},"cpu":{"pct":12}}
    """.utf8)
}

/// GET over the engine's local socket: HTTP/1.0 on a Unix socket, read to the end. nil when nothing answers.
public enum UnixSocket {
    public static func get(socket path: String, _ request: String, timeoutSec: Int = 3) -> Data? {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        var tv = timeval(tv_sec: timeoutSec, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: addr.sun_path) else { return nil }
        withUnsafeMutableBytes(of: &addr.sun_path) { $0.copyBytes(from: bytes) }
        let connected = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard connected == 0 else { return nil }
        let out = Array("GET \(request) HTTP/1.0\r\nHost: local\r\n\r\n".utf8)
        guard write(fd, out, out.count) == out.count else { return nil }
        var all = Data()
        var buffer = [UInt8](repeating: 0, count: 8192)
        while all.count < 1_000_000 {
            let n = read(fd, &buffer, buffer.count)
            if n <= 0 { break }
            all.append(buffer, count: n)
        }
        return body(of: all)
    }

    /// The body of a 200 answer; nil for any other status.
    public static func body(of response: Data) -> Data? {
        guard let split = response.range(of: Data("\r\n\r\n".utf8)),
              let head = String(data: response[response.startIndex..<split.lowerBound], encoding: .utf8),
              head.hasPrefix("HTTP/1."), head.split(separator: " ").dropFirst().first == "200" else { return nil }
        return response[split.upperBound...]
    }
}
