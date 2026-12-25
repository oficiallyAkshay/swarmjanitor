import Darwin
import Foundation
import SwarmJanitorCore

// swarmjanitor-probe: the engine starts it once and keeps it for its whole life. It writes one JSON line
// {"pressure":N} when the kernel's memory pressure level changes (read every second), and answers each "procs"
// line on its input with one {"procs":[...]} line, and each "self" line with one {"self":{"cpuMs":N,...}} line: the physical footprint of the engine, of this probe and of the programs the engine has running, and the CPU
// time of the engine, of the programs it started and has reaped, and of this probe, in milliseconds. It starts no
// program, and it ends when the engine does.

let out = FileHandle.standardOutput
let writeLock = NSLock()
func emit(_ line: String) {
    writeLock.lock()
    out.write(Data((line + "\n").utf8))
    writeLock.unlock()
}

let parent = getppid()
let encoder = JSONEncoder()

Thread.detachNewThread {
    while let line = readLine() {
        if line == "procs", let data = try? encoder.encode(Probe.processes()) {
            emit("{\"procs\":" + String(decoding: data, as: UTF8.self) + "}")
        } else if line == "self" {
            let engine = Probe.cpuMs(parent)
            let me = Probe.cpuMs(getpid())
            let total = engine.flatMap { e in me.map { e.own + e.children + $0.own } }
            let programs = Probe.programs(of: parent)
            emit("{\"self\":{\"cpuMs\":" + (total.map { String(Int($0.rounded())) } ?? "null") + ",\"rssKb\":\(Probe.rssKb(getpid())),\"footprintKb\":\(Probe.footprintKb(getpid())),\"engineKb\":\(Probe.footprintKb(parent)),\"programsKb\":\(programs.kb),\"programsNow\":\(programs.count)}}")
        }
    }
    exit(0) // input closed: the engine is gone
}

var last: Int32 = .min
while true {
    let level = Probe.pressureLevel() ?? -1
    if level != last {
        emit("{\"pressure\":\(level)}")
        last = level
    }
    if getppid() != parent { exit(0) }
    sleep(1)
}
