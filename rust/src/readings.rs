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

/// fseventsd's physical footprint in MB, read from the kernel table with no program started; `None` when it is not
/// listed or cannot be read.
pub fn fseventsd_mb() -> Option<f64> {
    let found = processes_where(&|p| p.comm == b"fseventsd");
    let pid = found.first()?.pid;
    let (_, kb) = sys::pid_cpu_footprint(pid)?;
    Some(kb as f64 / 1024.0)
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
        entries().len()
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
        push_where(rec, rule, &mut out);
    }
    out
}

/// One `kinfo_proc` record, made into a process in `out` when the rule accepts it.
fn push_where(rec: &[u8; KINFO_SIZE], rule: &dyn Fn(&Raw) -> bool, out: &mut Vec<Process>) {
    let comm = &rec[OFF_COMM..OFF_COMM + COMM_LEN];
    let comm = &comm[..comm.iter().position(|&c| c == 0).unwrap_or(COMM_LEN)];
    let raw = Raw {
        pid: i32_at(rec, OFF_PID),
        ppid: i32_at(rec, OFF_PPID),
        uid: i32_at(rec, OFF_UID) as u32,
        comm,
    };
    if !rule(&raw) {
        return;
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

/// The processes the rule accepts, read from the kernel with no program started. Empty when the kernel cannot be read.
/// Footprint and CPU stay zero here: they are read later, for the chosen candidates only.
pub fn processes_where(rule: &dyn Fn(&Raw) -> bool) -> Vec<Process> {
    let mut out = Vec::new();
    if crate::sys::each_kern_proc(&mut |rec| push_where(rec, rule, &mut out)) {
        return out;
    }
    crate::sys::kern_proc_all().map_or_else(Vec::new, |t| parse_where(&t, rule))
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
    let mut line = String::new();
    for a in rest[start..].split(|&c| c == 0).take(argc.max(0) as usize) {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&String::from_utf8_lossy(a));
    }
    // One argument or more were read; an empty first one still counts, as it did.
    (argc > 0).then_some(line)
}

/// Replaces the short name of each process the rule accepts with its full command line, read from the kernel with no
/// program started. A process that cannot be read keeps its name. Returns how many were read.
pub fn command_lines_where(procs: &mut [Process], rule: &dyn Fn(&Process) -> bool) -> usize {
    let mut read = 0;
    // One buffer for every process: a block of its own for each would stay in the heap after it was freed.
    let mut buf = Vec::new();
    for p in procs.iter_mut().filter(|p| rule(p)) {
        if crate::sys::kern_procargs_into(p.pid, &mut buf) {
            if let Some(line) = parse_procargs(&buf) {
                p.command = line;
                read += 1;
            }
        }
    }
    read
}

/// The candidate rule of the run loop: a process of the caller's own user whose parent is `launchd` (pid 1), which is
/// what a finished session leaves behind. Never pid 0 or 1 themselves.
pub fn orphan_of(uid: u32) -> impl Fn(&Raw) -> bool {
    move |p| p.uid == uid && p.ppid == 1 && p.pid > 1
}

/// The pids whose full command line is worth reading: the processes the rule accepts and every ancestor of one, found
/// by following parent pids inside the table. Nothing else is read, so the cost follows the candidates (a few) and not
/// the process count (hundreds). Sorted, each pid once.
pub fn args_wanted(table: &[Process], rule: &dyn Fn(&Raw) -> bool) -> Vec<i32> {
    let ppid_of: std::collections::HashMap<i32, i32> =
        table.iter().map(|p| (p.pid, p.ppid)).collect();
    let mut want = std::collections::BTreeSet::new();
    for p in table {
        let raw = Raw {
            pid: p.pid,
            ppid: p.ppid,
            uid: p.uid,
            comm: p.command.as_bytes(),
        };
        if !rule(&raw) {
            continue;
        }
        let mut pid = p.pid;
        // The hop count stops a loop in a table that changed while it was read.
        for _ in 0..64 {
            if pid <= 1 || !want.insert(pid) {
                break;
            }
            match ppid_of.get(&pid) {
                Some(&up) => pid = up,
                None => break,
            }
        }
    }
    want.into_iter().collect()
}

/// Full command lines for the candidates of `rule` and their ancestors only: `(pid, command line)`. A process whose
/// arguments cannot be read (it ended, or it is not this user's) is left out.
pub fn command_lines_for(table: &[Process], rule: &dyn Fn(&Raw) -> bool) -> Vec<(i32, String)> {
    args_wanted(table, rule)
        .into_iter()
        .filter_map(|pid| Some((pid, read_command_line(pid)?)))
        .collect()
}

/// Command lines kept between passes. A command line never changes for one process, and `(pid, started_ms)` names one
/// process for good, so a repeat pass reads `KERN_PROCARGS2` only for a process it has not seen: the cost of a pass
/// follows the new candidates and not the candidates there are.
#[derive(Default)]
pub struct CommandLines {
    kept: std::collections::HashMap<(i32, i64), String>,
}

impl CommandLines {
    /// Like `command_lines_where`, answering from the kept lines and asking `read` for the rest. A process that left
    /// the table is forgotten; one whose arguments could not be read is left out and asked again next pass.
    pub fn lines_where(
        &mut self,
        table: &[Process],
        rule: &dyn Fn(&Raw) -> bool,
        read: &dyn Fn(i32) -> Option<String>,
    ) -> Vec<(i32, String)> {
        let started: std::collections::HashMap<i32, i64> =
            table.iter().map(|p| (p.pid, p.started_ms)).collect();
        self.kept
            .retain(|(pid, at), _| started.get(pid) == Some(at));
        let mut out = Vec::new();
        for pid in args_wanted(table, rule) {
            let key = (pid, started[&pid]);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.kept.entry(key) {
                match read(pid) {
                    Some(args) => slot.insert(args),
                    None => continue,
                };
            }
            out.push((pid, self.kept[&key].clone()));
        }
        out
    }
}

/// The kernel's answer for one pid, parsed (`None` when it ended or is not this user's).
pub fn read_command_line(pid: i32) -> Option<String> {
    crate::sys::kern_procargs(pid)
        .as_deref()
        .and_then(parse_procargs)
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

    #[test]
    fn a_procargs_answer_reads_back_as_the_command_line() {
        let mut raw = 3u32.to_le_bytes().to_vec();
        raw.extend(b"/usr/bin/node\0\0\0node\0/tmp/a b.js\0--x\0HOME=/h\0");
        assert_eq!(
            parse_procargs(&raw).as_deref(),
            Some("node /tmp/a b.js --x")
        );
        assert_eq!(parse_procargs(&[1, 0]), None);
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

    fn proc(pid: i32, ppid: i32, uid: u32) -> Process {
        Process {
            pid,
            ppid,
            uid,
            ..Process::default()
        }
    }

    #[test]
    fn only_candidates_and_their_ancestors_have_their_arguments_read() {
        // 100 (mine, orphan) <- 50 <- 20 <- 1; 300 is mine with a running parent 200 (not a candidate); 400 is another user's orphan.
        let table = vec![
            proc(1, 0, 0),
            proc(20, 1, 501),
            proc(50, 20, 501),
            proc(100, 1, 501),
            proc(200, 20, 501),
            proc(300, 200, 501),
            proc(400, 1, 0),
        ];
        // Candidates: the caller's processes whose parent is launchd: 20 and 100.
        assert_eq!(args_wanted(&table, &orphan_of(501)), vec![20, 100]);
        // A rule that accepts 300 pulls in 200 and 20 only.
        assert_eq!(
            args_wanted(&table, &|p: &Raw| p.pid == 300),
            vec![20, 200, 300]
        );
        // Nothing accepted, nothing read.
        assert!(args_wanted(&table, &|_: &Raw| false).is_empty());
    }

    #[test]
    fn a_repeat_pass_reads_only_the_processes_it_has_not_seen() {
        use std::cell::RefCell;
        let table = vec![proc(1, 0, 0), proc(100, 1, 501), proc(101, 1, 501)];
        let asked = RefCell::new(Vec::new());
        let read = |pid: i32| {
            asked.borrow_mut().push(pid);
            Some(format!("p{pid}"))
        };
        let mut kept = CommandLines::default();
        let first = kept.lines_where(&table, &orphan_of(501), &read);
        assert_eq!(first.len(), 2);
        assert_eq!(asked.borrow().len(), 2);
        // Same table: nothing is asked again, the answer is the same.
        assert_eq!(kept.lines_where(&table, &orphan_of(501), &read), first);
        assert_eq!(asked.borrow().len(), 2);
        // Pid 100 ended and the number came back for a new process (another start time): it is read again.
        let mut later = table.clone();
        later[1].started_ms = 9;
        kept.lines_where(&later, &orphan_of(501), &read);
        assert_eq!(*asked.borrow(), vec![100, 101, 100]);
        // A process that cannot be read is left out and asked again.
        let none = |_: i32| None;
        let mut fresh = CommandLines::default();
        assert!(fresh.lines_where(&table, &orphan_of(501), &none).is_empty());
    }

    #[test]
    fn a_parent_loop_ends() {
        let table = vec![proc(10, 11, 501), proc(11, 10, 501)];
        assert_eq!(args_wanted(&table, &|p: &Raw| p.pid == 10), vec![10, 11]);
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
