import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct ItemGroupsTests {
    private func groups() -> [ItemGroups.Group] {
        ItemGroups.read { path in
            let name = path.components(separatedBy: "group=").last?.components(separatedBy: "&").first ?? ""
            return ItemGroups.madeUp[name]
        }
    }

    @Test func threeGroupsInOrderEachItemWithItsReason() {
        let g = groups()
        #expect(g.map(\.name) == ["clearable", "backstop", "never"])
        for group in g { for item in group.items { #expect(ItemGroups.line(item).contains(item.reason)) } }
        #expect(ItemGroups.line(g[0].items[0]) == "example-build-1: the judge lets it go now")
    }

    @Test func headingCountsAndMoreIsSaid() {
        let g = groups()
        #expect(ItemGroups.heading(g[1]) == "Waiting for the backstop (3)")
        #expect(ItemGroups.lines(g[1]).last == "and 2 more")
    }

    @Test func anUnreadGroupSaysSo() {
        let g = ItemGroups.read { _ in nil }
        #expect(g.allSatisfy { !$0.read })
        #expect(ItemGroups.heading(g[0]) == "Can be cleared now: not read")
    }

    @Test func noReasonIsStillSaid() {
        let item = ItemsAnswer.Item(path: "/a/b", agent: nil, session: nil, kind: "k", reason: "")
        #expect(ItemGroups.line(item) == "b: no reason given")
    }
}
