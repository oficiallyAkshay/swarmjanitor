//! Port of `src/launchd.mjs`: whether a process is a job launchd runs, or part of one. Pure: the text of
//! `launchctl list` (or the pids from any other reader) is given; no program is started here.

use crate::proc::pid_map;
use crate::types::Process;
use std::collections::HashSet;

/// The running jobs in `launchctl list` output (lines of pid, last exit status and label): the pids, each once.
pub fn parse_job_pids(text: &str) -> HashSet<i32> {
    let mut out = HashSet::new();
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let (Some(pid), Some(status), Some(_label)) = (w.next(), w.next(), w.next()) else {
            continue;
        };
        let status_ok = status == "-"
            || status
                .strip_prefix('-')
                .unwrap_or(status)
                .chars()
                .all(|c| c.is_ascii_digit())
                && !status.trim_start_matches('-').is_empty();
        if let (true, Ok(pid)) = (status_ok, pid.parse::<i32>()) {
            if pid > 0 {
                out.insert(pid);
            }
        }
    }
    out
}

/// Why `p` is kept as a job's: `p` itself, or a process above it, is a running job. `jobs` is `None` when launchd
/// could not be asked, and then every process is kept. `None` back means it is no job's.
pub fn job_keep(
    p: &Process,
    procs: &[Process],
    jobs: Option<&HashSet<i32>>,
) -> Option<&'static str> {
    let Some(jobs) = jobs else {
        return Some("launchd cannot be asked whether it is a job, so it is kept");
    };
    let by_pid = pid_map(procs);
    let mut seen = HashSet::new();
    let mut cur = Some(p);
    while let Some(c) = cur {
        if c.pid <= 1 || !seen.insert(c.pid) {
            break;
        }
        if jobs.contains(&c.pid) {
            return Some(if c.pid == p.pid {
                "launchd runs it as a job"
            } else {
                "it is part of a job launchd runs"
            });
        }
        cur = by_pid.get(&c.ppid).copied();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn only_lines_with_a_live_pid_are_jobs() {
        let text = "PID\tStatus\tLabel\n12\t0\tcom.apple.a\n-\t0\tcom.apple.b\n0\t0\tcom.apple.c\n  7  -9  x.y\n";
        let mut got: Vec<i32> = parse_job_pids(text).into_iter().collect();
        got.sort();
        assert_eq!(got, [7, 12]);
    }

    #[test]
    fn a_job_or_anything_under_one_is_kept_and_an_unknown_list_keeps_all() {
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(20, 1)];
        let jobs: HashSet<i32> = [10].into();
        assert_eq!(
            job_keep(&procs[1], &procs, Some(&jobs)),
            Some("launchd runs it as a job")
        );
        assert_eq!(
            job_keep(&procs[2], &procs, Some(&jobs)),
            Some("it is part of a job launchd runs")
        );
        assert_eq!(job_keep(&procs[3], &procs, Some(&jobs)), None);
        assert!(job_keep(&procs[3], &procs, None).is_some());
        let looped = [p(5, 6), p(6, 5)];
        assert_eq!(job_keep(&looped[0], &looped, Some(&jobs)), None);
    }
}
