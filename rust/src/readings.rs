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

/// Size of one `struct kinfo_proc` on macOS, as `sysctl kern.proc` returns it.
pub const KINFO_SIZE: usize = 648;
// Offsets in that struct: `p_starttime` (a timeval) at 0, `p_pid` at 40, `p_comm` (17 bytes) at 243, `cr_uid` at 420,
// `e_ppid` at 560.
const OFF_START: usize = 0;
const OFF_PID: usize = 40;
const OFF_COMM: usize = 243;
const OFF_UID: usize = 420;
const OFF_PPID: usize = 560;

fn word<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    b[at..at + N].try_into().unwrap_or([0; N])
}

/// The processes in one `kern.proc` buffer (`KINFO_SIZE` bytes each; a short tail is ignored). The command is the
/// kernel's short name, at most 16 bytes; the footprint and CPU time stay 0 until `usage` fills them.
pub fn parse_kinfo(buf: &[u8]) -> Vec<Process> {
    buf.as_chunks::<KINFO_SIZE>()
        .0
        .iter()
        .map(|c| {
            let sec = i64::from_ne_bytes(word(c, OFF_START));
            let usec = i32::from_ne_bytes(word(c, OFF_START + 8));
            let comm = &c[OFF_COMM..OFF_COMM + 17];
            let end = comm.iter().position(|b| *b == 0).unwrap_or(comm.len());
            Process {
                pid: i32::from_ne_bytes(word(c, OFF_PID)),
                ppid: i32::from_ne_bytes(word(c, OFF_PPID)),
                uid: u32::from_ne_bytes(word(c, OFF_UID)),
                started_ms: sec.saturating_mul(1000) + i64::from(usec) / 1000,
                command: String::from_utf8_lossy(&comm[..end]).into_owned(),
                ..Process::default()
            }
        })
        .collect()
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

    fn record(pid: i32, ppid: i32, uid: u32, comm: &str) -> Vec<u8> {
        let mut b = vec![0u8; KINFO_SIZE];
        b[OFF_START..OFF_START + 8].copy_from_slice(&1_700_000_000i64.to_ne_bytes());
        b[OFF_START + 8..OFF_START + 12].copy_from_slice(&250_000i32.to_ne_bytes());
        b[OFF_PID..OFF_PID + 4].copy_from_slice(&pid.to_ne_bytes());
        b[OFF_PPID..OFF_PPID + 4].copy_from_slice(&ppid.to_ne_bytes());
        b[OFF_UID..OFF_UID + 4].copy_from_slice(&uid.to_ne_bytes());
        b[OFF_COMM..OFF_COMM + comm.len()].copy_from_slice(comm.as_bytes());
        b
    }

    #[test]
    fn a_captured_table_parses_into_processes() {
        let mut buf = record(1, 0, 0, "launchd");
        buf.extend(record(4242, 1, 501, "a-tool"));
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
    fn a_process_that_is_gone_has_no_record() {
        assert!(process(i32::MAX).is_none());
    }
}
