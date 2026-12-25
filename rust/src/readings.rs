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

/// One process from a line of "pid start ppid uid command" (`ps -o pid=,lstart=,ppid=,uid=,command=`, run with
/// `TZ=UTC`). Footprint and CPU are not in this list and stay 0.
fn process_of(line: &str) -> Option<Process> {
    let (pid, started_ms, rest) = crate::owners::ps::split_line(line)?;
    let mut rest = rest;
    let ppid = crate::owners::ps::field(&mut rest)?.parse().ok()?;
    let uid = crate::owners::ps::field(&mut rest)?.parse().ok()?;
    let command = rest.trim_end().to_string();
    Some(Process { pid, ppid, uid, started_ms, footprint_kb: 0, cpu_ms: 0, command })
}

/// The processes in `text`, one per line; a line that does not parse is skipped.
pub fn parse_processes(text: &str) -> Vec<Process> {
    text.lines().filter_map(process_of).collect()
}

/// Every process of every owner, from one `ps` run read a line at a time (the same program and command text the
/// owner read uses, so a record and its marks match). Empty when `ps` cannot be read; the owner read then has
/// nothing to claim.
pub fn processes() -> Vec<Process> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let program = if cfg!(target_os = "macos") { "/bin/ps" } else { "ps" };
    let Ok(mut child) = Command::new(program)
        .args(["-axww", "-o", "pid=,lstart=,ppid=,uid=,command="])
        .env("TZ", "UTC")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let Some(out) = child.stdout.take() else {
        return Vec::new();
    };
    let deadline = std::time::Instant::now() + crate::owners::ps::READ_TIMEOUT;
    let mut list = Vec::new();
    for raw in BufReader::new(out).split(b'\n').map_while(Result::ok) {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break;
        }
        list.extend(process_of(&String::from_utf8_lossy(&raw)));
    }
    let _ = child.wait();
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_gives_a_process_and_a_padded_day_works() {
        let p = parse_processes("  42 Mon Dec  7 10:00:00 2026     1   501 /bin/x --a b\nnot a line\n");
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].pid, p[0].ppid, p[0].uid), (42, 1, 501));
        assert_eq!(p[0].command, "/bin/x --a b");
        assert_eq!(p[0].started_ms, 1_796_637_600_000);
    }

    #[test]
    fn the_live_list_holds_this_process() {
        let me = std::process::id() as i32;
        assert!(processes().iter().any(|p| p.pid == me));
    }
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
}
