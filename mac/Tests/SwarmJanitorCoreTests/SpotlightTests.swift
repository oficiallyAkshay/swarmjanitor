import Foundation
import Testing
@testable import SwarmJanitorCore

@Suite struct SpotlightTests {
    let home = "/Users/me"
    func facts(real: [String: String] = [:], files: Set<String> = [], owners: [String: UInt32] = [:]) -> Spotlight.FileFacts {
        return Spotlight.FileFacts(realPath: { real[$0] ?? $0 }, isFolder: { !files.contains($0) }, owner: { owners[$0] ?? 501 })
    }

    @Test func theHelperAddsOnlyTheCallersOwnRealFoldersUnderHome() {
        let fs = facts(real: ["/Users/me/link": "/Users/me/code"], files: ["/Users/me/file"], owners: ["/Users/me/root": 0])
        #expect(Spotlight.refusal("/Users/me/code", home: home, uid: 501, fs: fs) == nil)
        #expect(Spotlight.refusal("/Users/me", home: home, uid: 501, fs: fs) == "not under the home folder")
        #expect(Spotlight.refusal("/Users/me/", home: home, uid: 501, fs: fs) == "not a full path")
        #expect(Spotlight.refusal("/Users/alice/code", home: home, uid: 501, fs: fs) == "not under the home folder")
        #expect(Spotlight.refusal("/usr", home: home, uid: 501, fs: fs) == "not under the home folder")
        #expect(Spotlight.refusal("code", home: home, uid: 501, fs: fs) == "not a full path")
        #expect(Spotlight.refusal("/Users/me/code\n/usr", home: home, uid: 501, fs: fs) == "not a full path")
        #expect(Spotlight.refusal("/Users/me/link", home: home, uid: 501, fs: fs) == "not a real path")
        #expect(Spotlight.refusal("/Users/me/file", home: home, uid: 501, fs: fs) == "not a folder")
        #expect(Spotlight.refusal("/Users/me/root", home: home, uid: 501, fs: fs) == "not yours")
    }

    @Test func theRulesHoldOnRealFolders() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("swarmjanitor-spot-\(UUID().uuidString)")
        let real = try #require(Spotlight.FileFacts.live.realPath(FileManager.default.temporaryDirectory.path)) + "/" + dir.lastPathComponent
        try FileManager.default.createDirectory(atPath: real + "/code", withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(atPath: real + "/link", withDestinationPath: real + "/code")
        let uid = getuid()
        #expect(Spotlight.refusal(real + "/code", home: real, uid: uid, fs: .live) == nil)
        #expect(Spotlight.refusal(real + "/link", home: real, uid: uid, fs: .live) == "not a real path")
        #expect(Spotlight.refusal(real + "/gone", home: real, uid: uid, fs: .live) == "not a real path")
        #expect(Spotlight.refusal(real + "/code", home: real, uid: uid + 1, fs: .live) == "not yours")
    }

    @Test func onlyTheSwarmJanitorAppOfTheSameTeamMayCall() {
        #expect(Spotlight.callerRequirement(team: "AB12CD34EF") == "anchor apple generic and identifier \"io.github.swarmjanitor.app\" and certificate leaf[subject.OU] = \"AB12CD34EF\"")
        #expect(Spotlight.callerRequirement(team: nil) == nil)
        #expect(Spotlight.callerRequirement(team: "") == nil)
        #expect(Spotlight.callerRequirement(team: "X\" or true") == nil)
    }

    @Test func addingKeepsTheFormatAndEveryOtherExclusion() throws {
        let start = try PropertyListSerialization.data(fromPropertyList: ["Exclusions": ["/by/hand", "/Users/me/kept/"], "Other": 1],
                                                       format: .binary, options: 0)
        let (data, added) = try Spotlight.adding(["/Users/me/kept", "/Users/me/a", "/Users/me/a", "/Users/me/b"], to: start)
        #expect(added == ["/Users/me/a", "/Users/me/b"])
        #expect(try Spotlight.exclusions(data) == ["/by/hand", "/Users/me/kept", "/Users/me/a", "/Users/me/b"])
        #expect(data.starts(with: Data("bplist00".utf8)), "the file stays binary")
        let other = try PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
        #expect(other?["Other"] as? Int == 1)

        let empty = try PropertyListSerialization.data(fromPropertyList: ["Other": 1], format: .binary, options: 0)
        #expect(try Spotlight.adding(["/Users/me/a"], to: empty).added == ["/Users/me/a"], "a Mac with no list yet gets one")
        #expect(throws: (any Error).self) { try Spotlight.adding(["/x"], to: Data("broken".utf8)) }
    }

    @Test func theUndoRemovesOnlyWhatWasAdded() throws {
        let start = try PropertyListSerialization.data(fromPropertyList: ["Exclusions": ["/by/hand", "/Users/me/a/", "/Users/me/b"]], format: .binary, options: 0)
        let (data, removed) = try Spotlight.removing(["/Users/me/a", "/Users/me/gone"], from: start)
        #expect(removed == ["/Users/me/a"])
        #expect(try Spotlight.exclusions(data) == ["/by/hand", "/Users/me/b"])
    }

    @Test func theStatusCountsAndWarns() {
        var s = SpotlightStatus(mode: .helper, wanted: ["/Users/me/a", "/Users/me/b", "/Users/me/c"], excluded: ["/Users/me/a", "/Users/me/b"])
        #expect(s.summary == "2 folders excluded from Spotlight")
        #expect(s.missing == ["/Users/me/c"])
        #expect(s.warning == nil, "the helper keeps the list updated")
        s.mode = .manual
        #expect(s.warning == "Spotlight still indexes c")
        s.excluded = []
        #expect(s.warning == "Spotlight still indexes a and 2 more")
        s.excluded = ["/Users/me/a", "/Users/me/b", "/Users/me/c"]
        #expect(s.warning == nil)
        #expect(SpotlightStatus(mode: .helper, wanted: ["/x"], excluded: ["/x"]).summary == "1 folder excluded from Spotlight")
        #expect(SpotlightStatus.short("/Users/me/code/app", home: "/Users/me") == "~/code/app")
    }
}

@Suite struct SpotlightHelperDoorTests {
    @Test func theAppCallsOnlyTheHelperOfItsOwnTeam() {
        #expect(Spotlight.helperRequirement(team: "AB12CD34EF") == "anchor apple generic and identifier \"io.github.swarmjanitor.spotlight\" and certificate leaf[subject.OU] = \"AB12CD34EF\"")
        #expect(Spotlight.helperRequirement(team: nil) == nil)
        // The test host is Xcode's own runner on a Mac with Xcode (team-signed), and an unsigned one elsewhere: the
        // team read must be nil or a team the requirement accepts, never text it refuses.
        if let team = Spotlight.ownTeam() { #expect(Spotlight.helperRequirement(team: team) != nil) }
    }
}
