import Foundation

// The three groups of folders the window shows, read from GET /v1/items of Swarm Janitor's API and nothing else:
// what can be cleared now, what waits for the backstop, and what is never cleared. Each item carries the reason the
// API gives. Kept in its own file, beside the other views.

public struct ItemsAnswer: Decodable, Equatable, Sendable {
    public struct Item: Decodable, Equatable, Sendable {
        public var path: String
        public var agent: String?
        public var session: String?
        public var kind: String
        public var reason: String
    }
    public var group: String
    public var omitted: Int
    public var items: [Item]
    public var total: Int
}

public enum ItemGroups {
    /// The three groups, in the order the window shows them: the API's group name and its title.
    public static let groups: [(name: String, title: String)] = [
        ("clearable", "Can be cleared now"),
        ("backstop", "Waiting for the backstop"),
        ("never", "Never cleared"),
    ]
    public static let pageSize = 20

    public static func path(_ group: String) -> String { "/v1/items?group=\(group)&limit=\(pageSize)" }

    public struct Group: Equatable, Sendable {
        public var name: String
        public var title: String
        public var total: Int
        public var items: [ItemsAnswer.Item]
        /// False when the API gave no readable answer for this group.
        public var read: Bool
    }

    public static func read(_ get: ApiTransport) -> [Group] {
        groups.map { g in
            guard let data = get(path(g.name)), let answer = try? JSONDecoder().decode(ItemsAnswer.self, from: data) else {
                return Group(name: g.name, title: g.title, total: 0, items: [], read: false)
            }
            return Group(name: g.name, title: g.title, total: answer.total, items: answer.items, read: true)
        }
    }

    /// The heading of a group: its title and its count, or that it could not be read.
    public static func heading(_ group: Group) -> String {
        group.read ? "\(group.title) (\(group.total))" : "\(group.title): not read"
    }

    /// One line for an item: the folder's name, then why it is in this group. Never an item without a reason.
    public static func line(_ item: ItemsAnswer.Item) -> String {
        let name = item.path.split(separator: "/").last.map(String.init) ?? item.path
        let reason = item.reason.isEmpty ? "no reason given" : item.reason
        return "\(name): \(reason)"
    }

    /// What the group shows under its heading, and a note for the items it holds beyond the page.
    public static func lines(_ group: Group) -> [String] {
        var out = group.items.map(line)
        if group.items.isEmpty && group.read { out = ["Nothing here"] }
        if group.total > group.items.count { out.append("and \(group.total - group.items.count) more") }
        return out
    }

    public static let madeUp: [String: Data] = [
        "clearable": Data(#"{"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1-1","group":"clearable","omitted":0,"walkedAt":null,"items":[{"path":"/tmp/example-build-1","agent":"desktop","session":"s-1","kind":"session-scratch","reason":"the judge lets it go now"}],"next":null,"total":1}"#.utf8),
        "backstop": Data(#"{"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1-2","group":"backstop","omitted":0,"walkedAt":null,"items":[{"path":"/tmp/example-build-2","agent":null,"session":null,"kind":"build-cache","reason":"it is cleared when the disk runs low"}],"next":null,"total":3}"#.utf8),
        "never": Data(#"{"apiVersion":"1.2.0","changed":true,"at":"2026-12-24T10:00:00.000Z","cursor":"1-3","group":"never","omitted":0,"walkedAt":null,"items":[{"path":"/tmp/example-repo","agent":null,"session":null,"kind":"repository","reason":"it holds work that is not saved elsewhere"}],"next":null,"total":1}"#.utf8),
    ]
}
