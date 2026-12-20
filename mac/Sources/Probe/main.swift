import Darwin
import Foundation
import SwarmJanitorCore

// swarmjanitor-probe: the engine starts it once and keeps it for its whole life. It writes one JSON line
// {"pressure":N} when the kernel's memory pressure level changes (read every second), and answers each "procs"
// line on its input with one {"procs":[...]} line. It starts no program, and it ends when the engine does.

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
