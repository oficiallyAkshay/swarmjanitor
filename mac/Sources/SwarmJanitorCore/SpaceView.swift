import Foundation

// The space view of the menu bar window: disk space per agent, per session and per kind, read from GET /v1/space of
// Swarm Janitor's API (docs/api/openapi.json) and nothing else. Its own file: the other views do not share its code.

public struct SpaceCounts: Decodable, Equatable, Sendable {
    public var clearable: Double
    public var backstop: Double
    public var never: Double
    public var kept: Double
}

public struct SpaceGroup: Decodable, Equatable, Sendable {
    public var key: String
    public var counts: SpaceCounts
    public var bytes: SpaceCounts
    public var sized: SpaceCounts
}

public struct SpaceAnswer: Decodable, Equatable, Sendable {
    public var by: String
    public var walkedAt: String?
    public var items: [SpaceGroup]
    public var next: String?
}

public enum SpaceBy: String, CaseIterable, Sendable {
    case agent, session, kind

    public var title: String {
        switch self {
        case .agent: return "Per agent"
        case .session: return "Per session"
        case .kind: return "Per kind"
        }
    }
}

public enum SpaceView {
    public enum Reading: Equatable, Sendable {
        case groups(by: SpaceBy, [SpaceGroup], walkedAt: String?)
        case engineOff
        case unreadable
    }

    public static let pageLimit = 200
    public static let maxPages = 5

    public static func path(by: SpaceBy, after: String? = nil) -> String {
        var path = "/v1/space?by=\(by.rawValue)&limit=\(pageLimit)"
        if let after, let escaped = after.addingPercentEncoding(withAllowedCharacters: .alphanumerics) { path += "&after=\(escaped)" }
        return path
    }

    /// Reads every page of the answer (at most `maxPages`).
    public static func read(by: SpaceBy, _ get: ApiTransport) -> Reading {
        var groups: [SpaceGroup] = []
        var walkedAt: String?
        var after: String?
        for _ in 0..<maxPages {
            guard let data = get(path(by: by, after: after)) else { return .engineOff }
            guard let answer = try? JSONDecoder().decode(SpaceAnswer.self, from: data), answer.by == by.rawValue else { return .unreadable }
            groups += answer.items
            walkedAt = answer.walkedAt
            guard let next = answer.next else { break }
            after = next
        }
        return .groups(by: by, groups, walkedAt: walkedAt)
    }

    /// Decimal units, one decimal at most: 4200000000 is "4.2 GB".
    public static func size(_ bytes: Double) -> String {
        let units = ["B", "KB", "MB", "GB", "TB"]
        var value = max(0, bytes)
        var unit = 0
        while value >= 1000 && unit < units.count - 1 { value /= 1000; unit += 1 }
        if unit == 0 { return "\(Int(value)) B" }
        let rounded = (value * 10).rounded() / 10
        return rounded == rounded.rounded() ? "\(Int(rounded)) \(units[unit])" : "\(rounded) \(units[unit])"
    }

    /// One line for a group: what can be cleared now and what goes later. A size is only what the engine's walk
    /// measured, so a group with unsized folders says how many were sized.
    public static func line(_ group: SpaceGroup) -> String {
        var line = "\(group.key): \(size(group.bytes.clearable)) to clear"
        if group.bytes.backstop > 0 { line += ", \(size(group.bytes.backstop)) later" }
        let counted = group.counts.clearable, sized = group.sized.clearable
        if sized < counted { line += " (\(Int(sized)) of \(Int(counted)) folders sized)" }
        return line
    }

    /// Lines for the window: the biggest clearable first.
    public static func lines(_ reading: Reading) -> [String] {
        switch reading {
        case .engineOff: return ["Swarm Janitor is not running"]
        case .unreadable: return ["Space not read"]
        case .groups(_, let groups, _):
            if groups.isEmpty { return ["No folders found yet"] }
            let sorted = groups.sorted { ($0.bytes.clearable, $1.key) > ($1.bytes.clearable, $0.key) }
            return sorted.map(line)
        }
    }

    /// The same answer the contract gives for /v1/space, made up for tests and for a run with no engine.
    public static func madeUp(by: SpaceBy) -> Data {
        let key = ["agent": "desktop", "session": "s-1", "kind": "session-scratch"][by.rawValue] ?? "desktop"
        return Data("""
        {"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1798100000000-2","by":"\(by.rawValue)",
        "walkedAt":"2026-12-24T09:50:00.000Z","items":[
        {"key":"\(key)","counts":{"clearable":12,"backstop":3,"never":1,"kept":7},"bytes":{"clearable":4200000000,"backstop":310000000,"never":0,"kept":0},"sized":{"clearable":12,"backstop":3,"never":0,"kept":0}},
        {"key":"unknown","counts":{"clearable":0,"backstop":5,"never":0,"kept":2},"bytes":{"clearable":0,"backstop":90000000,"never":0,"kept":0},"sized":{"clearable":0,"backstop":5,"never":0,"kept":0}}],
        "next":null,"total":2}
        """.utf8)
    }
}
