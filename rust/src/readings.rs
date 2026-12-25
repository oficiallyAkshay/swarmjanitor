//! Part 1 (readings): memory, CPU and the process list, read from the kernel with no program started.
//! No body yet: it answers that nothing was read. It never writes the hot or cool verdict.

use crate::types::Process;

/// The kernel's memory pressure level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

/// The memory pressure level, or `None` when it is not read.
pub fn pressure() -> Option<Pressure> {
    None
}

/// Every process of every owner; empty until this part has a body.
pub fn processes() -> Vec<Process> {
    Vec::new()
}

/// Size of one `struct kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it
/// (`sys/sysctl.h`: `extern_proc` first, then `eproc`).
const KINFO_SIZE: usize = 648;
const OFF_STARTED_SEC: usize = 0;
const OFF_STARTED_USEC: usize = 8;
const OFF_PID: usize = 40;
const OFF_COMM: usize = 243;
const COMM_LEN: usize = 17;
const OFF_UID: usize = 420;
const OFF_PPID: usize = 560;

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

/// The full command lines already read, by pid and start time (the two name one process for good). A process that
/// stays in the list is read once; one that has gone leaves the cache at the next pass.
#[derive(Default)]
pub struct CommandCache {
    lines: std::collections::HashMap<(i32, i64), Option<String>>,
}

impl CommandCache {
    /// Replaces the short name of each process given with its full command line, read with `KERN_PROCARGS2`. Only the
    /// processes given are read, and only those not read before: the caller hands over the candidates, not the whole
    /// list (a pass over ~800 processes costs 12 to 21 ms on a Mac; see `docs/rust.md`). A process that cannot be read
    /// keeps its short name, and is not asked again. Gives how many were read this time.
    pub fn fill(&mut self, procs: &mut [Process]) -> usize {
        let mut seen = std::collections::HashSet::new();
        let mut buf = Vec::new();
        let mut read = 0;
        for p in procs.iter_mut() {
            let key = (p.pid, p.started_ms);
            seen.insert(key);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.lines.entry(key) {
                if buf.is_empty() {
                    buf = vec![0u8; crate::sys::arg_max()];
                }
                let line =
                    crate::sys::proc_args(p.pid, &mut buf).and_then(|n| command_line(&buf[..n]));
                read += usize::from(line.is_some());
                slot.insert(line);
            }
            if let Some(Some(line)) = self.lines.get(&key) {
                p.command = line.clone();
            }
        }
        self.lines.retain(|k, _| seen.contains(k));
        read
    }
}

/// The candidate rule of the run loop: a process of the caller's own user whose parent is `launchd` (pid 1), which is
/// what a finished session leaves behind. Never pid 0 or 1 themselves.
pub fn orphan_of(uid: u32) -> impl Fn(&Raw) -> bool {
    move |p| p.uid == uid && p.ppid == 1 && p.pid > 1
}

#[cfg(test)]
mod tests {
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
}
