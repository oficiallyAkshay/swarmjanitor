import Foundation

// The distribution view's model: what Swarm Janitor cleared and what it left alone, split seven ways, for space, memory
// or count, over a period. Read from the API's /v1/cleared (docs/api/openapi.json) and nothing else. Pure functions of
// the lines it is given, so it runs against the contract's example answers with no engine there. It lives in its own
// file: the per-agent view, the reasons view and the help panel are other files.

public struct ClearedLine: Decodable, Equatable, Sendable {
    public var at: String
    public var outcome: String
    public var count: Int
    public var bytes: Double
    public var memoryMb: Double
    public var app: String?
    public var type: String?
    public var source: String?
    public var company: String?
    public var agent: String?
    public var session: String?
    public var rule: String?
    public var what: String?
    public var reason: String?

    public init(at: String, outcome: String, count: Int = 1, bytes: Double = 0, memoryMb: Double = 0, app: String? = nil, type: String? = nil, source: String? = nil, company: String? = nil, agent: String? = nil, session: String? = nil, rule: String? = nil, what: String? = nil, reason: String? = nil) {
        self.at = at; self.outcome = outcome; self.count = count; self.bytes = bytes; self.memoryMb = memoryMb
        self.app = app; self.type = type; self.source = source; self.company = company; self.agent = agent
        self.session = session; self.rule = rule; self.what = what; self.reason = reason
    }

    public var isCleared: Bool { outcome == "cleared" }
}

public struct DiskPoint: Decodable, Equatable, Sendable {
    public var at: String
    public var freeBytes: Double
    public init(at: String, freeBytes: Double) { self.at = at; self.freeBytes = freeBytes }
}

public struct ClearedAnswer: Decodable, Equatable, Sendable {
    public var items: [ClearedLine]
    public var next: String?
    public var disk: [DiskPoint]
}

public enum Period: String, CaseIterable, Sendable {
    case today, week = "7d", month = "30d", all
}

public enum Split: String, CaseIterable, Sendable {
    case app, type, source, company, agent, session, rule
}

public enum Measure: String, CaseIterable, Sendable {
    case space, memory, count
}

/// One part of a split: its key, its value for the measure, how many lines it holds and its share of the whole.
public struct Part: Equatable, Sendable {
    public var key: String
    public var value: Double
    public var lines: Int
    public var share: Double
}

public struct Bucket: Equatable, Sendable {
    public var start: Date
    public var total: Double
    public var parts: [Part]
}

public struct Biggest: Equatable, Sendable {
    public var line: ClearedLine
    public var when: Date?
}

/// The path of a drill-down: each step is a split and the part opened in it.
public struct DrillPath: Equatable, Sendable {
    public var steps: [(split: Split, key: String)] = []
    public init() {}
    public static func == (a: DrillPath, b: DrillPath) -> Bool {
        a.steps.count == b.steps.count && zip(a.steps, b.steps).allSatisfy { $0.split == $1.split && $0.key == $1.key }
    }
    /// Open `key` of `split`: a split already on the path is not opened twice.
    public func opening(_ split: Split, _ key: String) -> DrillPath {
        var next = self
        if !steps.contains(where: { $0.split == split }) { next.steps.append((split, key)) }
        return next
    }
    /// Back one step.
    public func back() -> DrillPath {
        var next = self
        _ = next.steps.popLast()
        return next
    }
    /// The splits still open to choose for the next level.
    public var remaining: [Split] { Split.allCases.filter { s in !steps.contains(where: { $0.split == s }) } }
}

public enum Distribution {
    /// The key of a line that holds no value for a split. It is a part like any other, never dropped.
    public static let unknown = "unknown"

    public static func key(_ line: ClearedLine, _ split: Split) -> String {
        let raw: String?
        switch split {
        case .app: raw = line.app
        case .type: raw = line.type
        case .source: raw = line.source
        case .company: raw = line.company
        case .agent: raw = line.agent
        case .session: raw = line.session
        case .rule: raw = line.rule
        }
        guard let value = raw?.trimmingCharacters(in: .whitespaces), !value.isEmpty else { return unknown }
        return value
    }

    public static func value(_ line: ClearedLine, _ measure: Measure) -> Double {
        switch measure {
        case .space: return line.bytes
        case .memory: return line.memoryMb
        case .count: return Double(line.count)
        }
    }

    public static func total(_ lines: [ClearedLine], _ measure: Measure) -> Double {
        lines.reduce(0) { $0 + value($1, measure) }
    }

    public static func date(_ iso: String) -> Date? {
        let fractional = ISO8601DateFormatter()
        fractional.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = fractional.date(from: iso) { return d }
        return ISO8601DateFormatter().date(from: iso)
    }

    /// The lines of the period that ends at `now`. A line whose time is unreadable is kept, never dropped.
    public static func within(_ lines: [ClearedLine], _ period: Period, now: Date, calendar: Calendar = .current) -> [ClearedLine] {
        let from: Date?
        switch period {
        case .all: from = nil
        case .today: from = calendar.startOfDay(for: now)
        case .week: from = now.addingTimeInterval(-7 * 86_400)
        case .month: from = now.addingTimeInterval(-30 * 86_400)
        }
        guard let from else { return lines }
        return lines.filter { line in date(line.at).map { $0 >= from && $0 <= now } ?? true }
    }

    /// Cleared lines or left-alone lines.
    public static func only(_ lines: [ClearedLine], cleared: Bool) -> [ClearedLine] {
        lines.filter { $0.isCleared == cleared }
    }

    /// The lines inside every opened part of `path`.
    public static func narrowed(_ lines: [ClearedLine], _ path: DrillPath) -> [ClearedLine] {
        lines.filter { line in path.steps.allSatisfy { key(line, $0.split) == $0.key } }
    }

    /// The parts of `split`, largest first. Every key that holds a line is a part, the unknown one included: the parts
    /// add up to `total(lines, measure)`.
    public static func parts(_ lines: [ClearedLine], by split: Split, _ measure: Measure) -> [Part] {
        var sums: [String: (value: Double, lines: Int)] = [:]
        for line in lines {
            let k = key(line, split)
            let old = sums[k] ?? (0, 0)
            sums[k] = (old.value + value(line, measure), old.lines + 1)
        }
        let whole = sums.values.reduce(0) { $0 + $1.value }
        return sums
            .map { Part(key: $0.key, value: $0.value.value, lines: $0.value.lines, share: whole > 0 ? $0.value.value / whole : 0) }
            .sorted { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }
    }

    /// A timeline: a bucket for each hour (today) or day, each split into parts. Empty buckets between lines are kept.
    public static func timeline(_ lines: [ClearedLine], by split: Split, _ measure: Measure, _ period: Period, calendar: Calendar = .current) -> [Bucket] {
        let unit: Calendar.Component = period == .today ? .hour : .day
        var groups: [Date: [ClearedLine]] = [:]
        for line in lines {
            guard let at = date(line.at), let start = calendar.dateInterval(of: unit, for: at)?.start else { continue }
            groups[start, default: []].append(line)
        }
        guard let first = groups.keys.min(), let last = groups.keys.max() else { return [] }
        var out: [Bucket] = []
        var cursor = first
        while cursor <= last {
            let group = groups[cursor] ?? []
            out.append(Bucket(start: cursor, total: total(group, measure), parts: parts(group, by: split, measure)))
            guard let next = calendar.date(byAdding: unit, value: 1, to: cursor) else { break }
            cursor = next
        }
        return out
    }

    /// The free-disk line, by time.
    public static func diskLine(_ points: [DiskPoint]) -> [(at: Date, freeBytes: Double)] {
        points.compactMap { p in date(p.at).map { (at: $0, freeBytes: p.freeBytes) } }.sorted { $0.at < $1.at }
    }

    /// The largest single items cleared, each with when it went and why.
    public static func biggest(_ lines: [ClearedLine], _ measure: Measure = .space, limit: Int = 10) -> [Biggest] {
        only(lines, cleared: true)
            .sorted { value($0, measure) > value($1, measure) }
            .prefix(limit)
            .map { Biggest(line: $0, when: date($0.at)) }
    }

    public static let clearedPath = "/v1/cleared"

    /// Every page of /v1/cleared for `period`. nil when nothing answers or the answer is not the contract's.
    public static func read(_ get: ApiTransport, period: Period, maxPages: Int = 50) -> ClearedAnswer? {
        var all: [ClearedLine] = []
        var disk: [DiskPoint] = []
        var after: String? = nil
        for _ in 0..<maxPages {
            var path = "\(clearedPath)?period=\(period.rawValue)&limit=200"
            if let after { path += "&after=\(after)" }
            guard let data = get(path), let page = try? JSONDecoder().decode(ClearedAnswer.self, from: data) else { return nil }
            all += page.items
            disk = page.disk
            guard let next = page.next else { return ClearedAnswer(items: all, next: nil, disk: disk) }
            after = next
        }
        return ClearedAnswer(items: all, next: nil, disk: disk)
    }

    /// The contract's example answer for /v1/cleared, for tests and for a run with no engine.
    public static let madeUpCleared = Data("""
    {"apiVersion":"1.3.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-7","period":"7d","disk":[{"at":"2026-12-24T08:00:00.000Z","freeBytes":118000000000},{"at":"2026-12-24T09:00:00.000Z","freeBytes":121000000000}],"items":[{"at":"2026-12-24T08:10:00.000Z","outcome":"cleared","count":1,"bytes":2100000000,"memoryMb":0,"app":"Xcode","type":"build-cache","source":"DerivedData","company":"Acme","agent":"desktop","session":"s-1","rule":"derived-data","what":"/tmp/example-derived-1","reason":"the judge lets it go now"},{"at":"2026-12-24T08:40:00.000Z","outcome":"cleared","count":1,"bytes":900000000,"memoryMb":0,"app":"node","type":"session-scratch","source":"tmp","company":"Acme","agent":"desktop","session":"s-2","rule":"session-scratch","what":"/tmp/example-build-2","reason":"its session ended"},{"at":"2026-12-24T09:05:00.000Z","outcome":"cleared","count":1,"bytes":0,"memoryMb":640,"app":"Simulator","type":"process","source":"launchd","company":"Globex","agent":"cli","session":"s-3","rule":"idle-process","what":"example-simulator","reason":"idle past its limit"},{"at":"2026-12-23T22:30:00.000Z","outcome":"cleared","count":1,"bytes":300000000,"memoryMb":0,"app":null,"type":"worktree","source":"git","company":null,"agent":null,"session":null,"rule":"old-worktree","what":"/tmp/example-tree-1","reason":"merged and unchanged"},{"at":"2026-12-24T09:30:00.000Z","outcome":"left","count":1,"bytes":1500000000,"memoryMb":0,"app":"Xcode","type":"build-cache","source":"DerivedData","company":"Acme","agent":"desktop","session":"s-4","rule":"derived-data","what":"/tmp/example-derived-2","reason":"its owner is alive"},{"at":"2026-12-24T09:31:00.000Z","outcome":"left","count":1,"bytes":50000000,"memoryMb":0,"app":"node","type":null,"source":null,"company":"Globex","agent":"cli","session":"s-3","rule":null,"what":"/tmp/example-build-3","reason":"it holds unsaved work"}],"next":null,"total":6}
    """.utf8)
}
