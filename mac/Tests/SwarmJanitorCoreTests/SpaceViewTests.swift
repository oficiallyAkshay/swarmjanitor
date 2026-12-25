import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct SpaceViewTests {
    @Test func readsEachGroupingFromTheApiAndMatchesItsAnswer() {
        for by in SpaceBy.allCases {
            var asked: [String] = []
            let reading = SpaceView.read(by: by) { path in asked.append(path); return SpaceView.madeUp(by: by) }
            #expect(asked == ["/v1/space?by=\(by.rawValue)&limit=200"])
            guard case .groups(let got, let groups, let walkedAt) = reading else { Issue.record("no groups"); return }
            #expect(got == by)
            #expect(walkedAt == "2026-12-24T09:50:00.000Z")
            #expect(groups.map(\.key).count == 2)
            #expect(groups[0].bytes.clearable == 4_200_000_000)
        }
    }

    @Test func linesShowClearableAndLaterBiggestFirst() {
        let reading = SpaceView.read(by: .agent) { _ in SpaceView.madeUp(by: .agent) }
        #expect(SpaceView.lines(reading) == ["desktop: 4.2 GB to clear, 310 MB later", "unknown: 0 B to clear, 90 MB later"])
    }

    @Test func aGroupWithUnsizedFoldersSaysSo() {
        let zero = SpaceCounts(clearable: 0, backstop: 0, never: 0, kept: 0)
        let group = SpaceGroup(key: "a", counts: SpaceCounts(clearable: 4, backstop: 0, never: 0, kept: 0),
                               bytes: SpaceCounts(clearable: 2000, backstop: 0, never: 0, kept: 0),
                               sized: SpaceCounts(clearable: 3, backstop: 0, never: 0, kept: 0))
        #expect(SpaceView.line(group) == "a: 2 KB to clear (3 of 4 folders sized)")
        #expect(zero.kept == 0)
    }

    @Test func followsPagesAndStopsWhenNothingAnswers() {
        var calls = 0
        let page1 = Data(#"{"by":"kind","walkedAt":null,"items":[{"key":"a","counts":{"clearable":1,"backstop":0,"never":0,"kept":0},"bytes":{"clearable":1,"backstop":0,"never":0,"kept":0},"sized":{"clearable":1,"backstop":0,"never":0,"kept":0}}],"next":"c1"}"#.utf8)
        let reading = SpaceView.read(by: .kind) { path in
            calls += 1
            if calls == 1 { return page1 }
            #expect(path.hasSuffix("&after=c1"))
            return SpaceView.madeUp(by: .kind)
        }
        guard case .groups(_, let groups, _) = reading else { Issue.record("no groups"); return }
        #expect(groups.count == 3)
        #expect(SpaceView.read(by: .kind) { _ in nil } == .engineOff)
        #expect(SpaceView.read(by: .kind) { _ in Data("{}".utf8) } == .unreadable)
        #expect(SpaceView.read(by: .agent) { _ in SpaceView.madeUp(by: .kind) } == .unreadable)
    }

    @Test func sizesUseDecimalUnits() {
        #expect(SpaceView.size(0) == "0 B")
        #expect(SpaceView.size(999) == "999 B")
        #expect(SpaceView.size(1_500_000) == "1.5 MB")
        #expect(SpaceView.size(4_200_000_000) == "4.2 GB")
    }
}
