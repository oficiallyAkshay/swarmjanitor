//! Part 1 (readings): memory, CPU and the process list, read from the kernel with no program started.
//! The process list has a body; the pressure level has none yet. It never writes the hot or cool verdict.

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

/// Size of one `struct kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it
/// (`sys/sysctl.h`: `extern_proc` first, then `eproc`).
pub const KINFO_SIZE: usize = 648;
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

/// The processes in one `kern.proc` buffer (`KINFO_SIZE` bytes each; a short tail is ignored). The footprint and CPU
/// time stay 0 until `fill_usage` fills them.
pub fn parse_kinfo(buf: &[u8]) -> Vec<Process> {
    parse_where(buf, &|_| true)
}

/// Every process of every owner, from one `sysctl`; empty when the kernel cannot be read (and always off macOS).
pub fn processes() -> Vec<Process> {
    crate::sys::kern_proc_all_raw()
        .map(|b| parse_kinfo(&b))
        .unwrap_or_default()
}

/// One process now, read by its pid; `None` when it is gone.
pub fn process(pid: i32) -> Option<Process> {
    let raw = crate::sys::kern_proc_pid_raw(pid)?;
    parse_kinfo(&raw).into_iter().find(|p| p.pid == pid)
}

/// Fills the footprint and CPU time of the chosen processes only (`proc_pid_rusage`). A process of another user, or
/// one that ended, keeps 0.
pub fn fill_usage(procs: &mut [Process], chosen: &[i32]) {
    for p in procs.iter_mut().filter(|p| chosen.contains(&p.pid)) {
        if let Some((bytes, ns)) = crate::sys::pid_usage_raw(p.pid) {
            p.footprint_kb = bytes / 1024;
            p.cpu_ms = ns / 1_000_000;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinfo_record(pid: i32, ppid: i32, uid: u32, comm: &str) -> Vec<u8> {
        let mut b = vec![0u8; KINFO_SIZE];
        b[OFF_PID..OFF_PID + 4].copy_from_slice(&pid.to_ne_bytes());
        b[OFF_STARTED_SEC..OFF_STARTED_SEC + 8].copy_from_slice(&1_700_000_000i64.to_ne_bytes());
        b[OFF_STARTED_USEC..OFF_STARTED_USEC + 4].copy_from_slice(&250_000i32.to_ne_bytes());
        b[OFF_PPID..OFF_PPID + 4].copy_from_slice(&ppid.to_ne_bytes());
        b[OFF_UID..OFF_UID + 4].copy_from_slice(&uid.to_ne_bytes());
        b[OFF_COMM..OFF_COMM + comm.len()].copy_from_slice(comm.as_bytes());
        b
    }

    #[test]
    fn a_captured_table_parses_into_processes() {
        let mut buf = kinfo_record(1, 0, 0, "launchd");
        buf.extend(kinfo_record(4242, 1, 501, "a-tool"));
        buf.extend([0u8; 100]);
        let list = parse_kinfo(&buf);
        assert_eq!(list.len(), 2);
        assert_eq!((list[1].pid, list[1].ppid, list[1].uid), (4242, 1, 501));
        assert_eq!(list[1].command, "a-tool");
        assert_eq!(list[1].started_ms, 1_700_000_000_250);
        assert_eq!(list[1].footprint_kb, 0);
    }

    #[test]
    fn an_empty_or_short_table_gives_no_process() {
        assert!(parse_kinfo(&[]).is_empty());
        assert!(parse_kinfo(&[0u8; 647]).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_real_list_holds_this_process_with_its_own_parent_and_owner() {
        let me = std::process::id() as i32;
        let list = processes();
        let mine = list.iter().find(|p| p.pid == me).expect("this process");
        assert_eq!(mine.uid, owner_of_temp_dir());
        assert_eq!(Some(mine.ppid), parent_pid());
        assert!(list.iter().any(|p| p.pid == 1 && p.command == "launchd"));
        assert_eq!(process(me).map(|p| p.started_ms), Some(mine.started_ms));
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!(mine.started_ms <= now_ms && now_ms - mine.started_ms < 3_600_000);
    }

    #[cfg(target_os = "macos")]
    fn owner_of_temp_dir() -> u32 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(std::env::temp_dir())
            .map(|m| m.uid())
            .unwrap_or(u32::MAX)
    }

    #[cfg(target_os = "macos")]
    fn parent_pid() -> Option<i32> {
        std::os::unix::process::parent_id().try_into().ok()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn usage_is_read_for_the_chosen_only() {
        let me = std::process::id() as i32;
        let mut list = processes();
        fill_usage(&mut list, &[me]);
        let mine = list.iter().find(|p| p.pid == me).unwrap();
        assert!(mine.footprint_kb > 100 && mine.footprint_kb < 4_000_000);
        assert!(list.iter().filter(|p| p.footprint_kb > 0).count() == 1);
    }

    #[test]
    fn a_process_that_is_gone_has_no_kinfo_record() {
        assert!(process(i32::MAX).is_none());
    }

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
