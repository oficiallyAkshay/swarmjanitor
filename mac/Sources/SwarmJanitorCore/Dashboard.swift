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

/// A POST to the API: the status and body of the answer, or nil when nothing answers.
public typealias ApiPoster = @Sendable (_ path: String) -> (status: Int, body: Data?)?

public struct WindowCounts: Decodable, Equatable, Sendable {
    public struct Agents: Decodable, Equatable, Sendable {
        public var running: Int?
        public var stopped: Int?
    }
    public struct Period: Decodable, Equatable, Sendable {
        public var period: String
        public var cleared: Int?
        public var steppedIn: Int?
    }
    public var agents: Agents
    public var periods: [Period]
}

public struct Plan: Decodable, Equatable, Sendable {
    public struct Kind: Decodable, Equatable, Sendable {
        public var kind: String
        public var label: String
        public var things: Int?
        public var bytes: Double?
    }
    public var things: Int?
    public var bytes: Double?
    public var kinds: [Kind]
}

public struct Scorecard: Decodable, Equatable, Sendable {
    public struct Numbers: Decodable, Equatable, Sendable {
        public var diskFreedBytes: Double?
        public var memoryFreedMb: Double?
        public var cpuFreed: Double?
        public var stepIns: Int?
    }
    public struct Window: Decodable, Equatable, Sendable {
        public var window: String
        public var numbers: Numbers
    }
    public var windows: [Window]
}

public struct RunAnswer: Decodable, Equatable, Sendable {
    public var result: String
    public var started: Bool
    public var waits: Bool
}

public enum Dashboard {
    public static let statePath = "/v1/state"
    public static let countsPath = "/v1/counts"
    public static let planPath = "/v1/plan"
    public static let scorecardPath = "/v1/scorecard"
    public static let runPath = "/v1/run"
    public static let notMeasured = "not measured"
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

    /// The periods the picker offers: the scorecard's windows. `countsKey` is the matching period of /v1/counts, when it has one.
    public enum Period: String, CaseIterable, Sendable {
        case sixHours = "6h", day = "1d", week = "1w", month = "1mo"
        public var title: String {
            switch self {
            case .sixHours: return "6 hours"
            case .day: return "Day"
            case .week: return "Week"
            case .month: return "Month"
            }
        }
        var countsKey: String? { self == .day ? "day" : self == .week ? "week" : nil }
    }

    /// Everything the window shows, from the four reads. A part that did not answer is nil.
    public struct Snapshot: Equatable, Sendable {
        public var reading: Reading
        public var counts: WindowCounts?
        public var plan: Plan?
        public var scorecard: Scorecard?
    }

    public static func readAll(_ get: ApiTransport) -> Snapshot {
        func decode<T: Decodable>(_ path: String, _ type: T.Type) -> T? {
            get(path).flatMap { try? JSONDecoder().decode(type, from: $0) }
        }
        return Snapshot(reading: read(get), counts: decode(countsPath, WindowCounts.self),
                        plan: decode(planPath, Plan.self), scorecard: decode(scorecardPath, Scorecard.self))
    }

    // MARK: values: a null or missing answer is "not measured", never 0

    public static func count(_ n: Int?) -> String { n.map(String.init) ?? notMeasured }

    public static func bytes(_ b: Double?) -> String {
        guard let b else { return notMeasured }
        let units = ["bytes", "KB", "MB", "GB", "TB"]
        var value = b, i = 0
        while value >= 1000 && i < units.count - 1 { value /= 1000; i += 1 }
        return i == 0 ? "\(Int(value)) bytes" : String(format: "%.1f", value) + " " + units[i]
    }

    public static func megabytes(_ mb: Double?) -> String { mb.map { bytes($0 * 1_000_000) } ?? notMeasured }

    public static func cpu(_ pct: Double?) -> String { pct.map { String(format: "%.1f", $0) + " percent" } ?? notMeasured }

    // MARK: look B, "right now first"

    /// The top of the window: what a click on Run now would do.
    public static func rightNow(_ plan: Plan?) -> [String] {
        guard let plan else { return ["Run now would do: " + notMeasured] }
        var lines = ["Run now would delete \(count(plan.things)) things, freeing \(bytes(plan.bytes))"]
        for k in plan.kinds { lines.append("\(k.label): \(count(k.things)), \(bytes(k.bytes))") }
        return lines
    }

    public struct Row: Equatable, Sendable {
        public var label: String
        public var value: String
    }

    /// The counts that do not depend on the picker: agents that run, agents stopped and not cleared, things that can be deleted now.
    public static func counts(_ s: Snapshot) -> [Row] {
        [Row(label: "Agents running", value: count(s.counts?.agents.running)),
         Row(label: "Stopped, not cleared", value: count(s.counts?.agents.stopped)),
         Row(label: "Can be deleted now", value: count(s.plan?.things))]
    }

    /// The numbers of the chosen period: cleared, space, RAM and CPU saved, times it stepped in.
    public static func saved(_ s: Snapshot, _ period: Period) -> [Row] {
        let numbers = s.scorecard?.windows.first { $0.window == period.rawValue }?.numbers
        let counted = period.countsKey.flatMap { key in s.counts?.periods.first { $0.period == key } }
        return [Row(label: "Cleared", value: count(counted?.cleared)),
                Row(label: "Space saved", value: bytes(numbers?.diskFreedBytes)),
                Row(label: "RAM saved", value: megabytes(numbers?.memoryFreedMb)),
                Row(label: "CPU saved", value: cpu(numbers?.cpuFreed)),
                Row(label: "Times it stepped in", value: count(numbers?.stepIns ?? counted?.steppedIn))]
    }

    public struct Bar: Equatable, Sendable {
        public var period: Period
        public var bytes: Double?
    }

    /// The graph of space saved: one bar for each period; a period with no number has no bar height and reads "not measured".
    public static func graph(_ s: Snapshot) -> [Bar] {
        Period.allCases.map { p in Bar(period: p, bytes: s.scorecard?.windows.first { $0.window == p.rawValue }?.numbers.diskFreedBytes) }
    }

    // MARK: Run now

    /// What the window says after a click on Run now.
    public static func runMessage(status: Int, body: Data?) -> String {
        guard let body, let answer = try? JSONDecoder().decode(RunAnswer.self, from: body) else {
            return status == 501 ? "This engine cannot start a pass" : "Swarm Janitor answered something this app does not know"
        }
        switch answer.result {
        case "started": return "A pass started now"
        case "waits": return "Waiting for the Mac to cool, then a pass starts"
        case "running": return "A pass is already running"
        default: return "Swarm Janitor answered something this app does not know"
        }
    }

    /// Sends POST /v1/run and words the answer.
    public static func run(_ post: ApiPoster) -> String {
        guard let answer = post(runPath) else { return "Swarm Janitor is not running" }
        return runMessage(status: answer.status, body: answer.body)
    }

    public static let madeUpCounts = Data("""
    {"apiVersion":"1.3.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-7",
    "agents":{"running":3,"stopped":2,"walkedAt":"2026-12-24T09:50:00.000Z"},
    "periods":[{"period":"hour","cleared":4,"steppedIn":1},{"period":"day","cleared":31,"steppedIn":6},{"period":"week","cleared":212,"steppedIn":40}]}
    """.utf8)

    public static let madeUpPlan = Data("""
    {"apiVersion":"1.3.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-6","madeAt":"2026-12-24T09:50:00.000Z",
    "things":15,"bytes":4200000000,"sized":15,"kinds":[
    {"kind":"caches","label":"Caches and downloads that can be built again","things":12,"bytes":4000000000,"sized":12},
    {"kind":"leftovers","label":"Leftovers of finished sessions","things":3,"bytes":200000000,"sized":3}]}
    """.utf8)

    /// Four windows; CPU saved is null in every one, as the contract's example has it.
    public static let madeUpScorecard: Data = {
        func window(_ name: String, _ bytes: Int) -> String {
            "{\"window\":\"\(name)\",\"from\":\"2026-12-23T10:00:00.000Z\",\"to\":\"2026-12-24T10:00:00.000Z\",\"numbers\":{\"right\":null,\"wrong\":null,\"missed\":null,\"unclassifiedGb\":null,\"diskFreedBytes\":\(bytes),\"memoryFreedMb\":512,\"cpuFreed\":null,\"ownMemoryMb\":55,\"ownCpuPct\":0.6,\"processesStopped\":2,\"stepIns\":5,\"hotTimes\":1},\"hot\":[]}"
        }
        let windows = [window("6h", 52428800), window("1d", 104857600), window("1w", 157286400), window("1mo", 209715200)]
        return Data("{\"apiVersion\":\"1.3.0\",\"changed\":true,\"at\":\"2026-12-24T10:00:00.000Z\",\"cursor\":\"1798100000000-6\",\"windows\":[\(windows.joined(separator: ","))]}".utf8)
    }()

    public static let madeUpRun = Data("""
    {"apiVersion":"1.3.0","result":"started","started":true,"waits":false,"message":"A pass started now.","at":"2026-12-24T10:00:00.000Z"}
    """.utf8)

    /// The made-up answer of a route, or nil for a path the contract does not hold.
    public static func madeUp(_ path: String) -> Data? {
        switch path {
        case statePath: return madeUpState
        case countsPath: return madeUpCounts
        case planPath: return madeUpPlan
        case scorecardPath: return madeUpScorecard
        default: return nil
        }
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
        guard let answer = send(socket: path, method: "GET", request, timeoutSec: timeoutSec), answer.status == 200 else { return nil }
        return answer.body
    }

    /// POST with no body (Content-Length 0): the status and body of the answer, whatever the status.
    public static func post(socket path: String, _ request: String, timeoutSec: Int = 3) -> (status: Int, body: Data?)? {
        send(socket: path, method: "POST", request, timeoutSec: timeoutSec)
    }

    static func send(socket path: String, method: String, _ request: String, timeoutSec: Int) -> (status: Int, body: Data?)? {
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
        let length = method == "POST" ? "Content-Length: 0\r\n" : ""
        let out = Array("\(method) \(request) HTTP/1.0\r\nHost: local\r\n\(length)\r\n".utf8)
        guard write(fd, out, out.count) == out.count else { return nil }
        var all = Data()
        var buffer = [UInt8](repeating: 0, count: 8192)
        while all.count < 1_000_000 {
            let n = read(fd, &buffer, buffer.count)
            if n <= 0 { break }
            all.append(buffer, count: n)
        }
        return parse(all)
    }

    /// The status and body of an answer; nil when it is no HTTP answer.
    public static func parse(_ response: Data) -> (status: Int, body: Data?)? {
        guard let split = response.range(of: Data("\r\n\r\n".utf8)),
              let head = String(data: response[response.startIndex..<split.lowerBound], encoding: .utf8),
              head.hasPrefix("HTTP/1."), let code = head.split(separator: " ").dropFirst().first, let status = Int(code) else { return nil }
        return (status, response[split.upperBound...])
    }

    /// The body of a 200 answer; nil for any other status.
    public static func body(of response: Data) -> Data? {
        guard let answer = parse(response), answer.status == 200 else { return nil }
        return answer.body
    }
}
