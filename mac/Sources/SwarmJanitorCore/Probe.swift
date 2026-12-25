import Darwin
import Foundation

/// The kernel readings the engine's fast loop needs and Node cannot make without starting a program: the memory
/// pressure level and the process list. Both are system calls (sysctl, libproc); nothing here starts a program.
public enum Probe {
    /// The kernel's memory pressure level: 1 normal, 2 warn, 4 critical; nil when it cannot be read.
    public static func pressureLevel() -> Int32? {
        var level: Int32 = 0
        var size = MemoryLayout<Int32>.size
        return sysctlbyname("kern.memorystatus_vm_pressure_level", &level, &size, nil, 0) == 0 ? level : nil
    }

    /// Milliseconds per mach time unit: task and rusage times count in it.
    static let tickMs: Double = {
        var tb = mach_timebase_info_data_t()
        mach_timebase_info(&tb)
        return Double(tb.numer) / Double(tb.denom) / 1_000_000
    }()

    /// CPU time of process `pid` in milliseconds, user and system: its own and that of its children it has reaped.
    /// Nil when the kernel does not give it (another user's process, or gone).
    public static func cpuMs(_ pid: pid_t) -> (own: Double, children: Double)? {
        var info = rusage_info_v2()
        let ok = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V2, $0) }
        }
        guard ok == 0 else { return nil }
        return (Double(info.ri_user_time + info.ri_system_time) * tickMs,
                Double(info.ri_child_user_time + info.ri_child_system_time) * tickMs)
    }

    /// Physical footprint of process `pid` in KB (`ri_phys_footprint` of proc_pid_rusage, the number the memory bars
    /// are stated in); 0 when the kernel does not give it.
    public static func footprintKb(_ pid: pid_t) -> UInt64 {
        var info = rusage_info_v2()
        let ok = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V2, $0) }
        }
        return ok == 0 ? info.ri_phys_footprint / 1024 : 0
    }

    /// Footprint in KB and count of the programs `parent` has running now, this process left out.
    public static func programs(of parent: pid_t) -> (kb: UInt64, count: Int) {
        let mine = processes().filter { $0.ppid == parent && $0.pid != getpid() }
        return (mine.reduce(0) { $0 + footprintKb($1.pid) }, mine.count)
    }

    /// Resident memory of process `pid` in KB; 0 when the kernel does not give it.
    public static func rssKb(_ pid: pid_t) -> UInt64 {
        var task = proc_taskinfo()
        let size = Int32(MemoryLayout<proc_taskinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTASKINFO, 0, &task, size) == size else { return 0 }
        return task.pti_resident_size / 1024
    }

    public struct Proc: Encodable, Equatable {
        public let pid: Int32
        public let ppid: Int32
        public let uid: UInt32
        /// Start time, in milliseconds since 1970.
        public let startMs: Double
        /// Resident memory in KB; 0 when the process is another user's.
        public let rssKb: UInt64
        /// User and system CPU time in milliseconds; 0 when the process is another user's.
        public let cpuMs: Double
        /// True when the process is stopped (paused).
        public let stopped: Bool
        public let command: String
    }

    /// The arguments in a KERN_PROCARGS2 buffer: argc, the executable path, padding, then argc strings. Nil when
    /// the buffer is too short or holds fewer strings than argc says.
    public static func arguments(_ bytes: [UInt8]) -> [String]? {
        guard bytes.count >= 4 else { return nil }
        let argc = Int(bytes[0]) | Int(bytes[1]) << 8 | Int(bytes[2]) << 16 | Int(bytes[3]) << 24
        var i = 4
        while i < bytes.count && bytes[i] != 0 { i += 1 } // the executable path
        while i < bytes.count && bytes[i] == 0 { i += 1 } // its padding
        var args: [String] = []
        while args.count < argc && i < bytes.count {
            let start = i
            while i < bytes.count && bytes[i] != 0 { i += 1 }
            args.append(String(decoding: bytes[start..<i], as: UTF8.self))
            i += 1
        }
        return args.count == argc ? args : nil
    }

    static func commandLine(_ pid: pid_t) -> String? {
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > 0 else { return nil }
        var buf = [UInt8](repeating: 0, count: size)
        guard sysctl(&mib, 3, &buf, &size, nil, 0) == 0 else { return nil }
        return arguments(Array(buf.prefix(size))).map { $0.joined(separator: " ") }
    }

    /// Every process the kernel lists, from libproc and sysctl.
    public static func processes() -> [Proc] {
        let count = proc_listallpids(nil, 0)
        guard count > 0 else { return [] }
        var pids = [pid_t](repeating: 0, count: Int(count) + 64)
        let got = proc_listallpids(&pids, Int32(pids.count * MemoryLayout<pid_t>.size))
        var out: [Proc] = []
        for pid in pids.prefix(Int(max(got, 0))) where pid > 0 {
            var bsd = proc_bsdinfo()
            let bsdSize = Int32(MemoryLayout<proc_bsdinfo>.size)
            guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &bsd, bsdSize) == bsdSize else { continue }
            var task = proc_taskinfo()
            let taskSize = Int32(MemoryLayout<proc_taskinfo>.size)
            let haveTask = proc_pidinfo(pid, PROC_PIDTASKINFO, 0, &task, taskSize) == taskSize
            let name = withUnsafeBytes(of: bsd.pbi_comm) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
            out.append(Proc(
                pid: pid,
                ppid: Int32(bsd.pbi_ppid),
                uid: bsd.pbi_uid,
                startMs: Double(bsd.pbi_start_tvsec) * 1000 + Double(bsd.pbi_start_tvusec) / 1000,
                rssKb: haveTask ? task.pti_resident_size / 1024 : 0,
                cpuMs: haveTask ? Double(task.pti_total_user + task.pti_total_system) * tickMs : 0,
                stopped: bsd.pbi_status == UInt32(SSTOP),
                command: commandLine(pid) ?? name
            ))
        }
        return out
    }
}
