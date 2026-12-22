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

    @Test func cpuTimeOfThisProcessMatchesItsOwnRusage() throws {
        var x = 0.0
        for i in 0..<20_000_000 { x += Double(i).squareRoot() }
        #expect(x > 0)
        var ru = rusage()
        getrusage(RUSAGE_SELF, &ru)
        let before = Double(ru.ru_utime.tv_sec + ru.ru_stime.tv_sec) * 1000 + Double(ru.ru_utime.tv_usec + ru.ru_stime.tv_usec) / 1000
        let cpu = try #require(Probe.cpuMs(getpid()))
        getrusage(RUSAGE_SELF, &ru)
        let after = Double(ru.ru_utime.tv_sec + ru.ru_stime.tv_sec) * 1000 + Double(ru.ru_utime.tv_usec + ru.ru_stime.tv_usec) / 1000
        // Same clock, read between two rusage readings: the units are milliseconds, not mach ticks.
        #expect(cpu.own >= before - 1 && cpu.own <= after + 1)
        #expect(cpu.children >= 0)
        #expect(Probe.cpuMs(-1) == nil)
    }
}
