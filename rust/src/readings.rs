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
    let (pid, started_ms, rest) = crate::owners::split_line(line)?;
    let mut rest = rest;
    let ppid = crate::owners::field(&mut rest)?.parse().ok()?;
    let uid = crate::owners::field(&mut rest)?.parse().ok()?;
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
    let deadline = std::time::Instant::now() + crate::owners::READ_TIMEOUT;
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
