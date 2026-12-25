import Foundation
import Testing
@testable import SwarmJanitorCore

private var utc: Calendar { var c = Calendar(identifier: .gregorian); c.timeZone = TimeZone(identifier: "UTC")!; return c }
private let now = Distribution.date("2026-12-24T10:00:00.000Z")!

// The contract's example lines (docs/api/openapi.json, /v1/cleared), plus an old one for the longer periods.
private let lines: [ClearedLine] = [
    ClearedLine(at: "2026-12-24T08:10:00.000Z", outcome: "cleared", bytes: 2_100_000_000, app: "Xcode", type: "build-cache", source: "DerivedData", company: "Acme", agent: "desktop", session: "s-1", rule: "derived-data", what: "/tmp/example-derived-1", reason: "the judge lets it go now"),
    ClearedLine(at: "2026-12-24T08:40:00.000Z", outcome: "cleared", bytes: 900_000_000, app: "node", type: "session-scratch", source: "tmp", company: "Acme", agent: "desktop", session: "s-2", rule: "session-scratch"),
    ClearedLine(at: "2026-12-24T09:05:00.000Z", outcome: "cleared", memoryMb: 640, app: "Simulator", type: "process", source: "launchd", company: "Globex", agent: "cli", session: "s-3", rule: "idle-process"),
    ClearedLine(at: "2026-12-23T22:30:00.000Z", outcome: "cleared", bytes: 300_000_000, type: "worktree", source: "git", rule: "old-worktree"),
    ClearedLine(at: "2026-12-20T12:00:00.000Z", outcome: "cleared", bytes: 50_000_000, app: "Xcode", type: "build-cache", source: "DerivedData", company: "Acme", agent: "desktop", session: "s-0", rule: "derived-data"),
    ClearedLine(at: "2026-11-01T12:00:00.000Z", outcome: "cleared", bytes: 7_000_000, app: "node", company: "", agent: "cli", rule: "session-scratch"),
    ClearedLine(at: "2026-12-24T09:30:00.000Z", outcome: "left", bytes: 1_500_000_000, app: "Xcode", type: "build-cache", company: "Acme", agent: "desktop", session: "s-4", rule: "derived-data", reason: "its owner is alive"),
    ClearedLine(at: "2026-12-24T09:31:00.000Z", outcome: "left", bytes: 50_000_000, app: "node", type: "session-scratch", company: "Globex", agent: "cli", session: "s-3", rule: "session-scratch", reason: "it holds unsaved work"),
]

@Suite struct DistributionTests {
    @Test func everySplitForEveryPeriodAndMeasureAddsUpToTheTotal() {
        for period in Period.allCases {
            let inPeriod = Distribution.only(Distribution.within(lines, period, now: now, calendar: utc), cleared: true)
            for measure in Measure.allCases {
                let whole = Distribution.total(inPeriod, measure)
                for split in Split.allCases {
                    let parts = Distribution.parts(inPeriod, by: split, measure)
                    #expect(abs(parts.reduce(0) { $0 + $1.value } - whole) < 0.0001, "\(period) \(split) \(measure)")
                    #expect(parts.reduce(0) { $0 + $1.lines } == inPeriod.count)
                }
            }
        }
    }

    @Test func periodsCutTheLines() {
        func count(_ p: Period) -> Int { Distribution.within(lines, p, now: now, calendar: utc).count }
        #expect(count(.today) == 5)
        #expect(count(.week) == 7)
        #expect(count(.month) == 7)
        #expect(count(.all) == 8)
    }

    @Test func theUnknownPartIsAlwaysShown() {
        let cleared = Distribution.only(lines, cleared: true)
        for split in Split.allCases {
            let parts = Distribution.parts(cleared, by: split, .space)
            let missing = cleared.filter { Distribution.key($0, split) == Distribution.unknown }.count
            #expect(parts.filter { $0.key == Distribution.unknown }.map(\.lines) == (missing > 0 ? [missing] : []), "\(split)")
        }
        // An empty string is unknown too, and an unknown part with no bytes is still a part.
        let company = Distribution.parts(cleared, by: .company, .memory)
        #expect(company.contains { $0.key == Distribution.unknown && $0.value == 0 && $0.lines == 2 })
    }

    @Test func aPartOpensIntoASecondAndAThirdSplitAndBack() {
        let cleared = Distribution.only(lines, cleared: true)
        var path = DrillPath().opening(.company, "Acme")
        #expect(Distribution.total(Distribution.narrowed(cleared, path), .space) == 3_050_000_000)
        path = path.opening(.app, "Xcode")
        #expect(Distribution.parts(Distribution.narrowed(cleared, path), by: .source, .space).map(\.key) == ["DerivedData"])
        #expect(Distribution.total(Distribution.narrowed(cleared, path), .count) == 2)
        #expect(!path.remaining.contains(.company) && !path.remaining.contains(.app))
        // A split already opened is not opened again.
        #expect(path.opening(.company, "Globex") == path)
        path = path.back()
        #expect(path.steps.count == 1 && path.steps[0].key == "Acme")
        path = path.back()
        #expect(path == DrillPath() && Distribution.narrowed(cleared, path).count == cleared.count)
        // The unknown part opens like any other.
        #expect(Distribution.narrowed(cleared, DrillPath().opening(.company, Distribution.unknown)).count == 2)
    }

    @Test func theTimelineSplitsEachBucketAndKeepsEmptyOnes() {
        let cleared = Distribution.only(Distribution.within(lines, .week, now: now, calendar: utc), cleared: true)
        let days = Distribution.timeline(cleared, by: .company, .space, .week, calendar: utc)
        #expect(days.count == 5)
        #expect(days.first?.total == 50_000_000)
        #expect(days.map(\.total).reduce(0, +) == Distribution.total(cleared, .space))
        let hours = Distribution.timeline(Distribution.within(cleared, .today, now: now, calendar: utc), by: .app, .count, .today, calendar: utc)
        #expect(hours.count == 2 && hours[0].parts.map(\.key) == ["Xcode", "node"])
        let disk = Distribution.diskLine([DiskPoint(at: "2026-12-24T09:00:00.000Z", freeBytes: 2), DiskPoint(at: "2026-12-24T08:00:00.000Z", freeBytes: 1)])
        #expect(disk.map(\.freeBytes) == [1, 2])
    }

    @Test func theBiggestItemsCarryWhenAndWhy() {
        let top = Distribution.biggest(lines, .space, limit: 2)
        #expect(top.map(\.line.what) == ["/tmp/example-derived-1", nil])
        #expect(top[0].when == Distribution.date("2026-12-24T08:10:00.000Z"))
        #expect(top[0].line.reason == "the judge lets it go now")
    }

    @Test func whatItLeftAloneSplitsTheSameWaysWithItsReason() {
        let left = Distribution.only(lines, cleared: false)
        #expect(left.count == 2 && left.allSatisfy { $0.reason != nil })
        for split in Split.allCases {
            #expect(abs(Distribution.parts(left, by: split, .space).reduce(0) { $0 + $1.value } - 1_550_000_000) < 0.0001)
        }
    }

    @Test func readFollowsEveryPageAndAnswersNilWhenNothingAnswers() {
        let page1 = Data(#"{"items":[{"at":"2026-12-24T08:10:00.000Z","outcome":"cleared","count":1,"bytes":5,"memoryMb":0}],"next":"1","disk":[]}"#.utf8)
        let page2 = Data(#"{"items":[{"at":"2026-12-24T08:11:00.000Z","outcome":"left","count":1,"bytes":6,"memoryMb":0,"app":null}],"next":null,"disk":[{"at":"2026-12-24T08:00:00.000Z","freeBytes":9}]}"#.utf8)
        let answer = Distribution.read({ $0.contains("after=1") ? page2 : page1 }, period: .week)
        #expect(answer?.items.count == 2 && answer?.disk.count == 1)
        #expect(Distribution.read({ _ in nil }, period: .all) == nil)
        #expect(Distribution.read({ _ in Data("{}".utf8) }, period: .all) == nil)
    }
}
