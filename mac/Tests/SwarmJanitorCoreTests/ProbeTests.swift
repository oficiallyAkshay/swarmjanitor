import Darwin
import Testing
@testable import SwarmJanitorCore

@Suite struct ProbeTests {
    func buffer(_ argc: UInt8, _ parts: [String]) -> [UInt8] {
        var b: [UInt8] = [argc, 0, 0, 0]
        b += Array("/bin/exe".utf8) + [0, 0, 0]
        for p in parts { b += Array(p.utf8) + [0] }
        return b + Array("PATH=/bin".utf8) + [0]
    }

    @Test func argumentsReadsArgcStringsAfterThePathAndPadding() {
        #expect(Probe.arguments(buffer(2, ["node", "a b"])) == ["node", "a b"])
        // argc says 3, but only 2 strings follow: unreadable.
        #expect(Probe.arguments(buffer(3, ["node"])) == nil)
        #expect(Probe.arguments([1, 0]) == nil)
    }

    @Test func theKernelGivesALevelAndThisProcess() throws {
        let level = try #require(Probe.pressureLevel())
        #expect([1, 2, 4].contains(level))
        let me = try #require(Probe.processes().first { $0.pid == getpid() })
        #expect(me.ppid == getppid())
        #expect(me.uid == getuid())
        #expect(me.rssKb > 0)
        #expect(!me.command.isEmpty)
    }
}
