import Foundation

// The scorecard the window shows, read from GET /v1/scorecard (docs/api/openapi.json) and nothing else. A number the
// engine does not record yet is null in the answer: it is shown as "Not measured yet", never as a zero.

public struct Scorecard: Decodable, Equatable, Sendable {
    public struct Numbers: Decodable, Equatable, Sendable {
        public var right: Int?
        public var wrong: Int?
        public var missed: Int?
        public var unclassifiedGb: Double?
        public var diskFreedBytes: Double?
        public var memoryFreedMb: Double?
        public var cpuFreed: Double?
        public var ownMemoryMb: Double?
        public var ownCpuPct: Double?
        public var processesStopped: Int?
        public var stepIns: Int?
        public var hotTimes: Int?
    }
    public struct Spell: Decodable, Equatable, Sendable {
        public var kind: String
        public var start: String
        public var end: String
        public var seconds: Int
    }
    public struct Window: Decodable, Equatable, Sendable {
        public var window: String
        public var from: String
        public var to: String
        public var numbers: Numbers
        /// nil when the engine's log does not reach the window.
        public var hot: [Spell]?
    }

    public var apiVersion: String
    public var cursor: String
    public var windows: [Window]
}

public enum ScorecardView {
    public static let path = "/v1/scorecard"
    public static let notMeasured = "Not measured yet"

    public enum Reading: Equatable, Sendable {
        case card(Scorecard)
        case engineOff
        case unreadable
    }

    public static func read(_ get: ApiTransport) -> Reading {
        guard let data = get(path) else { return .engineOff }
        guard let card = try? JSONDecoder().decode(Scorecard.self, from: data) else { return .unreadable }
        return .card(card)
    }

    /// The names of the windows, in plain words.
    public static func title(_ window: String) -> String {
        switch window {
        case "6h": return "Last 6 hours"
        case "1d": return "Last day"
        case "1w": return "Last week"
        case "1mo": return "Last month"
        default: return window
        }
    }

    public struct Row: Equatable, Sendable, Identifiable {
        public var label: String
        public var value: String
        public var id: String { label }
    }

    /// Every number of the list with its unit, in the owner's order. The hot times are a graph, so the count is the
    /// graph's caption and not a row here.
    public static func rows(_ n: Scorecard.Numbers) -> [Row] {
        func count(_ v: Int?) -> String { v.map { String($0) } ?? notMeasured }
        return [
            Row(label: "Right", value: count(n.right)),
            Row(label: "Wrong", value: count(n.wrong)),
            Row(label: "Finished things missed", value: count(n.missed)),
            Row(label: "Left alone, could not classify", value: n.unclassifiedGb.map { "\(decimal($0)) GB" } ?? notMeasured),
            Row(label: "Disk space freed", value: n.diskFreedBytes.map { bytes($0) } ?? notMeasured),
            Row(label: "Memory freed", value: n.memoryFreedMb.map { "\(decimal($0)) MB" } ?? notMeasured),
            Row(label: "CPU freed", value: n.cpuFreed.map { "\(decimal($0)) percent of one core" } ?? notMeasured),
            Row(label: "Its own memory", value: n.ownMemoryMb.map { "\(decimal($0)) MB" } ?? notMeasured),
            Row(label: "Its own CPU", value: n.ownCpuPct.map { "\(decimal($0)) percent" } ?? notMeasured),
            Row(label: "Processes stopped", value: count(n.processesStopped)),
            Row(label: "Times it stepped in", value: count(n.stepIns)),
        ]
    }

    /// The caption of the hot graph.
    public static func hotCaption(_ w: Scorecard.Window) -> String {
        guard w.hot != nil, let n = w.numbers.hotTimes else { return "Times the Mac went hot: \(notMeasured)" }
        return "Times the Mac went hot: \(n)"
    }

    public struct Bar: Equatable, Sendable, Identifiable {
        public var index: Int
        public var kind: String
        public var seconds: Int
        /// Where the spell starts in the window, 0 to 1.
        public var position: Double
        public var id: Int { index }
    }

    /// The hot graph's points: one bar for each spell, placed by its start inside the window. nil when not measured.
    public static func bars(_ w: Scorecard.Window) -> [Bar]? {
        guard let hot = w.hot else { return nil }
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        guard let from = iso.date(from: w.from), let to = iso.date(from: w.to), to > from else { return [] }
        let span = to.timeIntervalSince(from)
        return hot.enumerated().map { i, s in
            let at = iso.date(from: s.start).map { $0.timeIntervalSince(from) / span } ?? 0
            return Bar(index: i, kind: s.kind, seconds: s.seconds, position: min(max(at, 0), 1))
        }
    }

    static func decimal(_ v: Double) -> String {
        v == v.rounded() ? String(Int(v)) : String(format: "%.1f", v)
    }

    static func bytes(_ v: Double) -> String {
        let gb = v / 1_000_000_000, mb = v / 1_000_000
        if gb >= 1 { return "\(decimal((gb * 10).rounded() / 10)) GB" }
        if mb >= 1 { return "\(decimal((mb * 10).rounded() / 10)) MB" }
        return "\(decimal((v / 1000 * 10).rounded() / 10)) KB"
    }

    /// The same answer the contract gives for /v1/scorecard, made up for tests and for a run with no engine.
    public static let madeUp = Data("""
    {"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-6","windows":[
    {"window":"6h","from":"2026-12-24T04:00:00.000Z","to":"2026-12-24T10:00:00.000Z","numbers":{"right":null,"wrong":null,"missed":null,"unclassifiedGb":null,"diskFreedBytes":52428800,"memoryFreedMb":512,"cpuFreed":null,"ownMemoryMb":55,"ownCpuPct":0.6,"processesStopped":2,"stepIns":5,"hotTimes":1},"hot":[{"kind":"memory","start":"2026-12-24T08:55:00.000Z","end":"2026-12-24T09:00:00.000Z","seconds":300}]},
    {"window":"1d","from":"2026-12-23T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","numbers":{"right":null,"wrong":null,"missed":null,"unclassifiedGb":null,"diskFreedBytes":104857600,"memoryFreedMb":512,"cpuFreed":null,"ownMemoryMb":55,"ownCpuPct":0.6,"processesStopped":2,"stepIns":5,"hotTimes":1},"hot":[{"kind":"memory","start":"2026-12-24T08:55:00.000Z","end":"2026-12-24T09:00:00.000Z","seconds":300}]},
    {"window":"1w","from":"2026-12-17T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","numbers":{"right":null,"wrong":null,"missed":null,"unclassifiedGb":null,"diskFreedBytes":null,"memoryFreedMb":null,"cpuFreed":null,"ownMemoryMb":null,"ownCpuPct":null,"processesStopped":null,"stepIns":null,"hotTimes":null},"hot":null},
    {"window":"1mo","from":"2026-11-24T10:00:00.000Z","to":"2026-12-24T10:00:00.000Z","numbers":{"right":null,"wrong":null,"missed":null,"unclassifiedGb":null,"diskFreedBytes":null,"memoryFreedMb":null,"cpuFreed":null,"ownMemoryMb":null,"ownCpuPct":null,"processesStopped":null,"stepIns":null,"hotTimes":null},"hot":null}]}
    """.utf8)
}
