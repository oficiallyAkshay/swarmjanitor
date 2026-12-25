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
pub fn processes_where(rule: &dyn Fn(&Raw) -> bool) -> Vec<Process> {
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

/// The command line in a raw `KERN_PROCARGS2` answer: the arguments (the program as it was started, then the rest)
/// joined by one space, as `ps` prints them. The count and the program path come first and the environment last; both
/// are skipped. `None` when the answer is cut or holds no argument.
pub fn parse_procargs2(buf: &[u8]) -> Option<String> {
    let argc = i32::from_le_bytes(buf.get(..4)?.try_into().ok()?);
    if argc <= 0 {
        return None;
    }
    let mut rest = &buf[4..];
    // The program path, then the NULs that pad it.
    rest = &rest[rest.iter().position(|&c| c == 0)?..];
    rest = &rest[rest.iter().position(|&c| c != 0)?..];
    let mut parts = Vec::new();
    for _ in 0..argc {
        let end = rest.iter().position(|&c| c == 0).unwrap_or(rest.len());
        parts.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = rest.get(end + 1..).unwrap_or(&[]);
    }
    Some(parts.join(" "))
}

/// The full command line of a process, or `fallback` (its short name) when the kernel refuses its arguments, as it
/// does for another user's process.
pub fn command_line(pid: i32, fallback: &str) -> String {
    crate::sys::kern_procargs2(pid)
        .and_then(|b| parse_procargs2(&b))
        .unwrap_or_else(|| fallback.to_string())
}

/// The full command lines already read, by process (pid and start time name one process for good). A command line
/// does not change while a process lives, so the kernel is asked once for each process that matters, not each turn.
#[derive(Default)]
pub struct CommandCache {
    lines: std::collections::HashMap<(i32, i64), String>,
}

impl CommandCache {
    /// How many command lines are held.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The look of the process list for the judge. Full command lines are read (once, then from `cache`) only for the
/// candidates and the processes above them, which are the only ones the judge matches against the protected entries;
/// every other process keeps its short name. The cache keeps only the processes of this turn. `procs` stays `None`
/// when the table is unread.
pub fn process_look(
    uid: u32,
    now_ms: i64,
    home: &str,
    cands: &[Process],
    cache: &mut CommandCache,
) -> crate::judge::Look {
    let table = crate::sys::kern_proc_all();
    let procs = table.map(|t| {
        let all = parse_where(&t, &|_| true);
        let mut wanted = std::collections::HashSet::new();
        for c in cands {
            let mut pid = c.pid;
            while pid > 1 && wanted.insert(pid) {
                match all.iter().find(|p| p.pid == pid) {
                    Some(p) => pid = p.ppid,
                    None => break,
                }
            }
        }
        let mut kept = std::collections::HashMap::new();
        let list = all
            .into_iter()
            .map(|p| {
                let command = if wanted.contains(&p.pid) {
                    let key = (p.pid, p.started_ms);
                    let line = cache
                        .lines
                        .remove(&key)
                        .unwrap_or_else(|| command_line(p.pid, &p.command));
                    kept.insert(key, line.clone());
                    line
                } else {
                    p.command
                };
                crate::types::ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command,
                }
            })
            .collect::<Vec<_>>();
        cache.lines = kept;
        list
    });
    crate::judge::Look {
        read: procs.is_some(),
        now_ms,
        user_id: uid,
        procs,
        protected: Some(Vec::new()),
        protected_entries: Some(crate::protected::default_entries()),
        home: home.to_string(),
        ..crate::judge::Look::default()
    }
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

    fn procargs(argc: i32, path: &str, pad: usize, args: &[&str], env: &[&str]) -> Vec<u8> {
        let mut b = argc.to_le_bytes().to_vec();
        b.extend(path.as_bytes());
        b.extend(vec![0u8; 1 + pad]);
        for a in args.iter().chain(env) {
            b.extend(a.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn the_command_line_is_the_arguments_without_the_path_padding_or_environment() {
        let b = procargs(
            3,
            "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus",
            3,
            &[
                "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus",
                "-x",
                "a b",
            ],
            &["HOME=/Users/x", "PATH=/bin"],
        );
        assert_eq!(
            parse_procargs2(&b).as_deref(),
            Some("/Applications/Notes Plus.app/Contents/MacOS/Notes Plus -x a b")
        );
    }

    #[test]
    fn a_cut_or_empty_answer_has_no_command_line() {
        assert_eq!(parse_procargs2(&[]), None);
        assert_eq!(parse_procargs2(&procargs(0, "/bin/x", 0, &[], &[])), None);
        assert_eq!(parse_procargs2(&[1, 0, 0, 0, b'/', b'x']), None);
        // A cut inside the arguments gives what was there.
        let mut b = procargs(2, "/bin/x", 0, &["/bin/x", "one"], &[]);
        b.truncate(b.len() - 1);
        assert_eq!(parse_procargs2(&b).as_deref(), Some("/bin/x one"));
    }

    #[test]
    fn this_process_reads_its_own_full_command_line_on_a_mac() {
        let me = std::process::id() as i32;
        let got = command_line(me, "fallback");
        if cfg!(target_os = "macos") {
            let first = std::env::args().next().unwrap();
            assert!(got.starts_with(&first), "{got}");
        } else {
            assert_eq!(got, "fallback");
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
    fn the_command_line_is_the_arguments_after_the_path_and_never_the_environment() {
        let mut buf = 3i32.to_le_bytes().to_vec();
        buf.extend(b"node-bin\0\0\0node\0run.js\0--x\0TERM=dumb\0");
        assert_eq!(parse_procargs(&buf).as_deref(), Some("node run.js --x"));
        assert_eq!(parse_procargs(&[1, 0]), None);
        assert_eq!(parse_procargs(&0i32.to_le_bytes()), None);
    }

    #[test]
    fn the_look_reads_command_lines_only_for_candidates_and_their_parents_and_keeps_them() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let me = std::process::id() as i32;
        let mine = processes_where(&|p| p.pid == me);
        assert_eq!(mine.len(), 1);
        let mut cache = CommandCache::default();
        // No candidate: no command line is read.
        let look = process_look(crate::current_uid(), 0, "/h", &[], &mut cache);
        assert!(cache.is_empty());
        assert!(look.procs.is_some_and(|p| p.len() > 1));
        // A planted line stands for a read already made: the cache answers and the kernel is not asked again.
        cache
            .lines
            .insert((me, mine[0].started_ms), "planted".into());
        let look = process_look(crate::current_uid(), 0, "/h", &mine, &mut cache);
        let procs = look.procs.unwrap();
        let own = procs.iter().find(|p| p.pid == me).unwrap();
        assert_eq!(own.command, "planted");
        // Only this process and the ones above it were read; the rest of the table keeps short names.
        assert!(
            cache.len() >= 2 && cache.len() < procs.len() / 2,
            "{}",
            cache.len()
        );
        // A turn with no candidate lets the cache go.
        process_look(crate::current_uid(), 0, "/h", &[], &mut cache);
        assert!(cache.is_empty());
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
