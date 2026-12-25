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

/// The look of the process list: every process with its full command line, and the shipped protected entries with
/// the home folder, so the judge can ask who is protected. `None` list parts stay `None` when the table is unread.
pub fn process_look(uid: u32, now_ms: i64, home: &str) -> crate::judge::Look {
    let table = crate::sys::kern_proc_all();
    let procs = table.map(|t| {
        parse_where(&t, &|_| true)
            .into_iter()
            .map(|p| crate::types::ProcRef {
                pid: p.pid,
                ppid: p.ppid,
                uid: p.uid,
                command: command_line(p.pid, &p.command),
            })
            .collect::<Vec<_>>()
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
}
