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

/// The arguments in a `KERN_PROCARGS2` answer: an `argc` (4 bytes), the executable path, NUL padding, then `argc`
/// NUL-ended arguments (the environment after them is not read). `None` when the answer is too short or cut.
pub fn parse_procargs2(buf: &[u8]) -> Option<Vec<String>> {
    let argc = u32::from_le_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let rest = &buf[4..];
    let exec_end = rest.iter().position(|&b| b == 0)?;
    let rest = &rest[exec_end..];
    let start = rest.iter().position(|&b| b != 0)?;
    let mut out = Vec::new();
    let mut parts = rest[start..].split(|&b| b == 0);
    for _ in 0..argc {
        out.push(String::from_utf8_lossy(parts.next()?).into_owned());
    }
    Some(out)
}

/// Full command lines for the candidates of `rule` and their ancestors only: `(pid, arguments)`. A process whose
/// arguments cannot be read (it ended, or it is not this user's) is left out.
pub fn command_lines_where(
    table: &[Process],
    rule: &dyn Fn(&Raw) -> bool,
) -> Vec<(i32, Vec<String>)> {
    args_wanted(table, rule)
        .into_iter()
        .filter_map(|pid| {
            let args = crate::sys::proc_args(pid)
                .as_deref()
                .and_then(parse_procargs2)?;
            Some((pid, args))
        })
        .collect()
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
    fn a_parent_loop_ends() {
        let table = vec![proc(10, 11, 501), proc(11, 10, 501)];
        assert_eq!(args_wanted(&table, &|p: &Raw| p.pid == 10), vec![10, 11]);
    }

    #[test]
    fn procargs2_gives_the_arguments_and_not_the_environment() {
        let mut b = 3u32.to_le_bytes().to_vec();
        b.extend(b"/bin/node\0\0\0");
        b.extend(b"node\0--flag\0/scratch/x\0HOME=/h\0");
        assert_eq!(
            parse_procargs2(&b),
            Some(vec![
                "node".to_string(),
                "--flag".to_string(),
                "/scratch/x".to_string()
            ])
        );
        // Cut short: fewer arguments than argc says.
        assert_eq!(parse_procargs2(&b[..20]), None);
        assert_eq!(parse_procargs2(&[1, 0]), None);
    }
}
