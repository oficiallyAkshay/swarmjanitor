//! Part 1 (readings): memory pressure, CPU and the process list, read from the kernel with no program started. It
//! reads only; the hot or cool verdict is the watch's (`heat.rs`) and is logged, never written to a file.
//!
//! Node reads the same three through the Swift probe (`src/probe.mjs`: pressure, process list) and `os.cpus()`
//! (`cpuSampler` in `src/engine.mjs`); this part reads the kernel directly, so the probe is not needed.

use crate::sys;
use crate::types::Process;

/// The kernel's memory pressure level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

impl Pressure {
    /// The kernel's `kern.memorystatus_vm_pressure_level` values: 1, 2 and 4.
    pub fn from_level(level: i32) -> Option<Pressure> {
        match level {
            1 => Some(Pressure::Normal),
            2 => Some(Pressure::Warn),
            4 => Some(Pressure::Critical),
            _ => None,
        }
    }

    /// The name the log uses.
    pub fn name(self) -> &'static str {
        match self {
            Pressure::Normal => "normal",
            Pressure::Warn => "warn",
            Pressure::Critical => "critical",
        }
    }

    pub fn is_hot(self) -> bool {
        self != Pressure::Normal
    }
}

/// The memory pressure level, or `None` when it is not read.
pub fn pressure() -> Option<Pressure> {
    sys::pressure_level().and_then(Pressure::from_level)
}

/// CPU use of the whole machine since the last call, in percent to one decimal: `cpuSampler` of `src/engine.mjs`.
#[derive(Debug, Default)]
pub struct CpuMeter {
    last: Option<(u64, u64)>,
}

impl CpuMeter {
    /// Gives the use since the previous call from the kernel's `(idle, total)` tick counters; `None` on the first
    /// call, or when no tick passed or the counters could not be read.
    pub fn percent(&mut self, ticks: Option<(u64, u64)>) -> Option<f64> {
        let now = ticks?;
        let last = self.last.replace(now)?;
        let total = now.1.wrapping_sub(last.1) & 0xffff_ffff;
        let idle = now.0.wrapping_sub(last.0) & 0xffff_ffff;
        (total > 0).then(|| ((1.0 - idle as f64 / total as f64) * 1000.0).round() / 10.0)
    }

    /// One reading from the kernel.
    pub fn read(&mut self) -> Option<f64> {
        self.percent(sys::cpu_ticks())
    }
}

/// One entry of the kernel's process table, before the footprint and path are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub started_ms: i64,
    pub stopped: bool,
}

/// Size of `struct kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it.
pub const KINFO_SIZE: usize = 648;
const OFF_STARTTIME: usize = 0;
const OFF_STAT: usize = 36;
const OFF_PID: usize = 40;
const OFF_UID: usize = 420;
const OFF_PPID: usize = 560;
/// `SSTOP`: stopped by a signal.
const SSTOP: u8 = 4;

fn le<const N: usize>(buf: &[u8; KINFO_SIZE], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&buf[at..at + N]);
    out
}

/// Parses the kernel's process table: `struct kinfo_proc` back to back. A partial entry at the end is dropped.
pub fn parse_table(buf: &[u8]) -> Vec<Entry> {
    buf.as_chunks::<KINFO_SIZE>()
        .0
        .iter()
        .map(|k| Entry {
            pid: i32::from_ne_bytes(le(k, OFF_PID)),
            ppid: i32::from_ne_bytes(le(k, OFF_PPID)),
            uid: u32::from_ne_bytes(le(k, OFF_UID)),
            started_ms: i64::from_ne_bytes(le(k, OFF_STARTTIME)) * 1000
                + i64::from(i32::from_ne_bytes(le(k, OFF_STARTTIME + 8))) / 1000,
            stopped: k[OFF_STAT] == SSTOP,
        })
        .filter(|e| e.pid > 0)
        .collect()
}

/// The process table with no footprint or path read: one system call, the cheap part of a pass.
pub fn entries() -> Vec<Entry> {
    sys::proc_table().map_or_else(Vec::new, |t| parse_table(&t))
}

/// One table entry made into a process: the footprint and CPU time (0 for a process this user may not read, as the
/// probe gives) and the path each cost one system call, so a pass reads them only for the entries it chose.
pub fn fill(e: &Entry) -> Process {
    let (cpu_ms, footprint_kb) = sys::pid_cpu_footprint(e.pid).unwrap_or((0, 0));
    Process {
        pid: e.pid,
        ppid: e.ppid,
        uid: e.uid,
        started_ms: e.started_ms,
        footprint_kb,
        cpu_ms,
        stopped: e.stopped,
        command: sys::pid_path(e.pid).unwrap_or_default(),
    }
}

/// Every process of every owner, each one filled. Starts no program.
pub fn processes() -> Vec<Process> {
    entries().iter().map(fill).collect()
}

/// Where the run loop gets what it reads. The kernel is the real source; a test gives recorded readings.
pub trait Source {
    fn now_ms(&mut self) -> i64;
    fn pressure(&mut self) -> Option<Pressure>;
    fn cpu_pct(&mut self) -> Option<f64>;
    fn processes(&mut self) -> Vec<Process>;
    /// How many processes there are. A source that can count without building the list overrides it.
    fn process_count(&mut self) -> usize {
        self.processes().len()
    }
}

/// The kernel, read directly.
#[derive(Debug, Default)]
pub struct Kernel {
    cpu: CpuMeter,
}

impl Source for Kernel {
    fn now_ms(&mut self) -> i64 {
        crate::log::now_ms()
    }
    fn pressure(&mut self) -> Option<Pressure> {
        pressure()
    }
    fn cpu_pct(&mut self) -> Option<f64> {
        self.cpu.read()
    }
    fn processes(&mut self) -> Vec<Process> {
        processes()
    }
    fn process_count(&mut self) -> usize {
        sys::process_count().unwrap_or_else(|| entries().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_levels_are_the_kernels() {
        assert_eq!(Pressure::from_level(1), Some(Pressure::Normal));
        assert_eq!(Pressure::from_level(2), Some(Pressure::Warn));
        assert_eq!(Pressure::from_level(4), Some(Pressure::Critical));
        assert_eq!(Pressure::from_level(3), None);
        assert!(
            !Pressure::Normal.is_hot() && Pressure::Warn.is_hot() && Pressure::Critical.is_hot()
        );
    }

    #[test]
    fn cpu_percent_is_the_busy_share_of_the_ticks_since_the_last_reading() {
        let mut m = CpuMeter::default();
        assert_eq!(m.percent(Some((100, 200))), None);
        assert_eq!(m.percent(Some((150, 300))), Some(50.0));
        assert_eq!(m.percent(Some((150, 300))), None);
        assert_eq!(m.percent(Some((151, 303))), Some(66.7));
        assert_eq!(m.percent(None), None);
    }

    #[test]
    fn the_table_parser_reads_the_fields_at_their_offsets() {
        let mut table = vec![0u8; KINFO_SIZE * 2 + 10];
        let put = |t: &mut Vec<u8>, i: usize, at: usize, bytes: &[u8]| {
            t[i * KINFO_SIZE + at..i * KINFO_SIZE + at + bytes.len()].copy_from_slice(bytes)
        };
        put(&mut table, 0, OFF_PID, &7i32.to_ne_bytes());
        put(&mut table, 0, OFF_PPID, &1i32.to_ne_bytes());
        put(&mut table, 0, OFF_UID, &501u32.to_ne_bytes());
        put(
            &mut table,
            0,
            OFF_STARTTIME,
            &1_700_000_000i64.to_ne_bytes(),
        );
        put(&mut table, 0, OFF_STARTTIME + 8, &250_000i32.to_ne_bytes());
        put(&mut table, 0, OFF_STAT, &[SSTOP]);
        put(&mut table, 1, OFF_PID, &0i32.to_ne_bytes());
        let got = parse_table(&table);
        assert_eq!(
            got,
            [Entry {
                pid: 7,
                ppid: 1,
                uid: 501,
                started_ms: 1_700_000_000_250,
                stopped: true
            }]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_kernel_table_holds_this_process_at_the_offsets() {
        let me = std::process::id() as i32;
        let table = parse_table(&sys::proc_table().unwrap());
        let mine = table
            .iter()
            .find(|e| e.pid == me)
            .expect("this process is in the table");
        let parent = std::os::unix::process::parent_id() as i32;
        assert_eq!(mine.ppid, parent);
        // The test program was built by the user who runs it.
        let exe = std::env::current_exe().unwrap();
        let owner = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&exe).unwrap());
        assert_eq!(mine.uid, owner);
        assert!(!mine.stopped);
        let now = crate::log::now_ms();
        assert!(
            mine.started_ms <= now && mine.started_ms > now - 24 * 3_600_000,
            "{}",
            mine.started_ms
        );
        let (cpu, kb) = sys::pid_cpu_footprint(me).unwrap();
        assert!(kb > 0 && cpu < 3_600_000);
        assert!(sys::pid_path(me)
            .unwrap()
            .ends_with(exe.file_name().unwrap().to_str().unwrap()));
        assert!(pressure().is_some());
        assert!(sys::cpu_ticks().is_some());
    }
}

/// Size of one `struct kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it
/// (`sys/sysctl.h`: `extern_proc` first, then `eproc`).
const OFF_STARTED_SEC: usize = 0;
const OFF_STARTED_USEC: usize = 8;
const OFF_COMM: usize = 243;
const COMM_LEN: usize = 17;

/// What the table gives for one process before anything is copied: a rule judges these and only a match is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Raw<'a> {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub comm: &'a [u8],
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The processes of a raw `kinfo_proc` table that the rule accepts. A rule that refuses a process costs no allocation,
/// so a narrow rule reads the list without building every entry. A short last entry is ignored.
pub fn parse_where(table: &[u8], rule: &dyn Fn(&Raw) -> bool) -> Vec<Process> {
    let mut out = Vec::new();
    for rec in table.as_chunks::<KINFO_SIZE>().0 {
        let comm = &rec[OFF_COMM..OFF_COMM + COMM_LEN];
        let comm = &comm[..comm.iter().position(|&c| c == 0).unwrap_or(COMM_LEN)];
        let raw = Raw {
            pid: i32_at(rec, OFF_PID),
            ppid: i32_at(rec, OFF_PPID),
            uid: i32_at(rec, OFF_UID) as u32,
            comm,
        };
        if !rule(&raw) {
            continue;
        }
        let sec = i64::from_le_bytes(
            rec[OFF_STARTED_SEC..OFF_STARTED_SEC + 8]
                .try_into()
                .unwrap_or([0; 8]),
        );
        let usec = i32_at(rec, OFF_STARTED_USEC) as i64;
        out.push(Process {
            pid: raw.pid,
            ppid: raw.ppid,
            uid: raw.uid,
            started_ms: sec * 1000 + usec / 1000,
            command: String::from_utf8_lossy(comm).into_owned(),
            ..Process::default()
        });
    }
    out
}

/// The processes the rule accepts, read from the kernel with no program started. Empty when the kernel cannot be read.
/// Footprint and CPU stay zero here: they are read later, for the chosen candidates only.
///
/// Each process is read on its own (`proc_pidinfo`), so the table of every process (about 650 bytes each) is never
/// held; the table of `kern_proc_all` is the fallback when the pid list cannot be read.
pub fn processes_where(rule: &dyn Fn(&Raw) -> bool) -> Vec<Process> {
    let mut out = Vec::new();
    let listed = crate::sys::for_each_process(&mut |pid, ppid, uid, comm, sec, usec| {
        if rule(&Raw {
            pid,
            ppid,
            uid,
            comm,
        }) {
            out.push(Process {
                pid,
                ppid,
                uid,
                started_ms: sec * 1000 + i64::from(usec) / 1000,
                command: String::from_utf8_lossy(comm).into_owned(),
                ..Process::default()
            });
        }
    });
    if listed {
        return out;
    }
    crate::sys::kern_proc_all().map_or_else(Vec::new, |t| parse_where(&t, rule))
}

/// The command line of a `KERN_PROCARGS2` answer: an `i32` argc, the executable path, NUL padding, then argc strings
/// each ended by NUL (the environment after them is left out). The arguments are joined by single spaces.
pub fn command_line(raw: &[u8]) -> Option<String> {
    let argc = i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?);
    if argc < 0 {
        return None;
    }
    let mut rest = &raw[4..];
    let exec_end = rest.iter().position(|b| *b == 0)?;
    rest = &rest[exec_end..];
    let skip = rest.iter().position(|b| *b != 0).unwrap_or(rest.len());
    rest = &rest[skip..];
    let mut out = String::new();
    for i in 0..argc {
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&String::from_utf8_lossy(&rest[..end]));
        if end >= rest.len() {
            break;
        }
        rest = &rest[end + 1..];
    }
    Some(out)
}

/// The size of the first `KERN_PROCARGS2` read; an answer that fills it is read again with `ARGS_SECOND_READ`.
const ARGS_FIRST_READ: usize = 4 * 1024;

/// The size of the second read. The arguments come before the environment, so a read cut short in the environment still
/// holds the command line; the `kern.argmax` size (1 MiB on a Mac) was filled by one process with a large environment
/// and raised the idle peak of the engine past its 2 MB bar.
const ARGS_SECOND_READ: usize = 32 * 1024;

/// The full command lines already read, by pid and start time (the two name one process for good). A process that
/// stays in the list is read once; one that has gone leaves the cache at the next pass.
#[derive(Default)]
pub struct CommandCache {
    lines: std::collections::HashMap<(i32, i64), Option<Box<str>>>,
}

impl CommandCache {
    /// Reads the full command line of each process given that was not read before, with `KERN_PROCARGS2`, and keeps it
    /// by pid and start time: the one copy of it, which `line` gives back. Only the processes given are read: the
    /// caller hands over the candidates, not the whole list (a pass over ~800 processes costs 12 to 21 ms on a Mac;
    /// see `docs/rust.md`). A process that cannot be read is not asked again; one that left the list is forgotten.
    /// Gives how many were read this time.
    pub fn read_new(&mut self, procs: &[Process]) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut small = vec![0u8; ARGS_FIRST_READ];
        let mut big = Vec::new();
        let mut read = 0;
        for p in procs {
            let key = (p.pid, p.started_ms);
            seen.insert(key);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.lines.entry(key) {
                // The kernel touches every page of the buffer it is given, so the small one answers nearly all
                // processes and the larger one is made only when an answer fills the small one.
                let line = match crate::sys::proc_args(p.pid, &mut small) {
                    Some(n) if n < small.len() => command_line(&small[..n]),
                    Some(_) => {
                        if big.is_empty() {
                            big = vec![0u8; ARGS_SECOND_READ];
                        }
                        crate::sys::proc_args(p.pid, &mut big).and_then(|n| command_line(&big[..n]))
                    }
                    None => None,
                };
                read += usize::from(line.is_some());
                // Kept at its exact size: the string built by `command_line` carries the slack of its growth.
                slot.insert(line.map(String::into_boxed_str));
            }
        }
        self.lines.retain(|k, _| seen.contains(k));
        read
    }

    /// The full command line read for `p`, or `None` when it was not read or could not be.
    pub fn line(&self, p: &Process) -> Option<&str> {
        self.lines.get(&(p.pid, p.started_ms))?.as_deref()
    }

    /// `read_new`, then replaces the short name of each process given with its full command line (a second copy of
    /// it, so the loop does not call this).
    pub fn fill(&mut self, procs: &mut [Process]) -> usize {
        let read = self.read_new(procs);
        for p in procs.iter_mut() {
            if let Some(line) = self.line(p) {
                p.command = line.to_string();
            }
        }
        read
    }
}

/// The command line in a raw `KERN_PROCARGS2` answer: a 4-byte argument count, the executable path, its padding of
/// NULs, then the arguments, each ended by a NUL. The environment that follows is never read. `None` when the answer
/// is too short or holds no argument.
pub fn parse_procargs(buf: &[u8]) -> Option<String> {
    let argc = i32::from_le_bytes(buf.get(..4)?.try_into().ok()?);
    let rest = buf.get(4..)?;
    let after_path = rest.iter().position(|&c| c == 0)?;
    let rest = &rest[after_path..];
    let start = rest.iter().position(|&c| c != 0)?;
    let mut args = Vec::new();
    for a in rest[start..].split(|&c| c == 0).take(argc.max(0) as usize) {
        args.push(String::from_utf8_lossy(a).into_owned());
    }
    if args.is_empty() {
        return None;
    }
    Some(args.join(" "))
}

/// Replaces the short name of each process the rule accepts with its full command line, read from the kernel with no
/// program started. A process that cannot be read keeps its name. Returns how many were read.
pub fn command_lines_where(procs: &mut [Process], rule: &dyn Fn(&Process) -> bool) -> usize {
    let mut read = 0;
    for p in procs.iter_mut().filter(|p| rule(p)) {
        if let Some(line) = crate::sys::kern_procargs(p.pid)
            .as_deref()
            .and_then(parse_procargs)
        {
            p.command = line;
            read += 1;
        }
    }
    read
}

/// The candidate rule of the run loop: a process of the caller's own user whose parent is `launchd` (pid 1), which is
/// what a finished session leaves behind. Never pid 0 or 1 themselves.
pub fn orphan_of(uid: u32) -> impl Fn(&Raw) -> bool {
    move |p| p.uid == uid && p.ppid == 1 && p.pid > 1
}

#[cfg(test)]
mod raw_tests {
    use super::*;

    fn record(pid: i32, ppid: i32, uid: u32, comm: &str) -> Vec<u8> {
        let mut r = vec![0u8; KINFO_SIZE];
        r[OFF_STARTED_SEC..OFF_STARTED_SEC + 8].copy_from_slice(&1_700_000_000i64.to_le_bytes());
        r[OFF_STARTED_USEC..OFF_STARTED_USEC + 4].copy_from_slice(&500_000i32.to_le_bytes());
        r[OFF_PID..OFF_PID + 4].copy_from_slice(&pid.to_le_bytes());
        r[OFF_PPID..OFF_PPID + 4].copy_from_slice(&ppid.to_le_bytes());
        r[OFF_UID..OFF_UID + 4].copy_from_slice(&uid.to_le_bytes());
        r[OFF_COMM..OFF_COMM + comm.len()].copy_from_slice(comm.as_bytes());
        r
    }

    #[test]
    fn only_the_processes_the_rule_accepts_are_built() {
        let mut table = record(100, 1, 501, "node");
        table.extend(record(101, 1, 0, "daemon"));
        table.extend(record(102, 100, 501, "child"));
        table.extend(record(1, 0, 0, "launchd"));
        table.extend(vec![0u8; 10]); // a short tail is ignored
        let got = parse_where(&table, &orphan_of(501));
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].pid, got[0].ppid, got[0].uid), (100, 1, 501));
        assert_eq!(got[0].command, "node");
        assert_eq!(got[0].started_ms, 1_700_000_000_500);
        assert_eq!(parse_where(&table, &|_| true).len(), 4);
    }

    fn raw(argc: i32, exec: &str, args: &[&str], env: &[&str]) -> Vec<u8> {
        let mut v = argc.to_ne_bytes().to_vec();
        v.extend(exec.as_bytes());
        v.extend([0, 0, 0]);
        for a in args.iter().chain(env) {
            v.extend(a.as_bytes());
            v.push(0);
        }
        v
    }

    #[test]
    fn the_command_line_is_the_arguments_without_the_environment() {
        let r = raw(3, "/bin/node", &["node", "a.js", "--x"], &["HOME=/h"]);
        assert_eq!(command_line(&r).as_deref(), Some("node a.js --x"));
    }

    #[test]
    fn a_short_or_cut_answer_gives_what_it_holds_or_nothing() {
        assert_eq!(command_line(&[1, 0]), None);
        let r = raw(2, "/bin/x", &["x", "cut"], &[]);
        assert_eq!(command_line(&r[..r.len() - 1]).as_deref(), Some("x cut"));
        assert_eq!(command_line(&(-1i32).to_ne_bytes()), None);
    }

    #[test]
    fn the_cache_reads_a_process_once_and_forgets_one_that_left() {
        let mut cache = CommandCache::default();
        cache.fill(&mut []);
        let mut gone = vec![Process {
            pid: i32::MAX,
            command: "ghost".into(),
            ..Process::default()
        }];
        assert_eq!(cache.fill(&mut gone), 0);
        assert_eq!(gone[0].command, "ghost");
        assert_eq!(cache.lines.len(), 1);
        cache.fill(&mut []);
        assert!(cache.lines.is_empty());
        if cfg!(target_os = "macos") {
            let me = std::process::id() as i32;
            let mut mine = processes_where(&|p| p.pid == me);
            assert_eq!(cache.fill(&mut mine), 1);
            let first = mine[0].command.clone();
            assert!(first.contains('/'), "{first}");
            let mut again = processes_where(&|p| p.pid == me);
            assert_eq!(cache.fill(&mut again), 0, "read again");
            assert_eq!(again[0].command, first);
            // The loop reads without a second copy: the list keeps the short name and the cache gives the line.
            let list = processes_where(&|p| p.pid == me);
            assert_eq!(cache.read_new(&list), 0);
            assert_ne!(list[0].command, first);
            assert_eq!(cache.line(&list[0]), Some(first.as_str()));
        }
    }

    #[test]
    fn the_kernel_list_holds_this_process_when_read_on_a_mac() {
        let me = std::process::id() as i32;
        let got = processes_where(&|p| p.pid == me);
        if cfg!(target_os = "macos") {
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].uid, crate::current_uid());
        } else {
            assert!(got.is_empty());
        }
    }

    #[test]
    fn reading_each_process_gives_what_the_kernel_table_gives_for_this_process() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let me = std::process::id() as i32;
        let each = processes_where(&|p| p.pid == me);
        let table = crate::sys::kern_proc_all().expect("the table reads");
        let whole = parse_where(&table, &|p| p.pid == me);
        assert_eq!(each.len(), 1);
        assert_eq!(whole.len(), 1);
        assert_eq!(
            (each[0].ppid, each[0].uid, &each[0].command),
            (whole[0].ppid, whole[0].uid, &whole[0].command)
        );
        assert_eq!(each[0].started_ms, whole[0].started_ms);
        assert!(
            processes_where(&|_| true).len() > 10,
            "the whole list reads"
        );
    }

    #[test]
    fn the_process_count_from_the_pid_list_matches_the_table_within_a_few() {
        let table = entries().len() as i64;
        let counted = sys::process_count();
        if cfg!(target_os = "macos") {
            let counted = counted.expect("the pid list reads") as i64;
            assert!(counted > 10 && (counted - table).abs() <= 25, "{counted} vs {table}");
        } else {
            assert_eq!(counted, None);
        }
    }

    #[test]
    fn the_command_line_is_the_arguments_after_the_path_and_never_the_environment() {
        let mut buf = 3i32.to_le_bytes().to_vec();
        buf.extend(b"node-bin\0\0\0node\0run.js\0--x\0TERM=dumb\0");
        assert_eq!(parse_procargs(&buf).as_deref(), Some("node run.js --x"));
        assert_eq!(parse_procargs(&[1, 0]), None);
        assert_eq!(parse_procargs(&0i32.to_le_bytes()), None);
    }

    #[test]
    fn a_process_that_cannot_be_read_keeps_its_name() {
        let mut list = vec![Process {
            pid: i32::MAX,
            command: "node".into(),
            ..Process::default()
        }];
        assert_eq!(command_lines_where(&mut list, &|_| true), 0);
        assert_eq!(list[0].command, "node");
    }
}
