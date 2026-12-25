//! Part 2 (owners): who owns each process and folder. The session marks of a process are read from the kernel; the
//! owner of a process or a folder is not decided yet: `Unknown` keeps the item.

use crate::sys;
use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};
use std::collections::HashMap;

/// The session marks of a process, from its environment: the agent session that started it (`parseOwners` of
/// `src/virama.mjs`). A mark that appears twice with different values counts as none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionMarks {
    /// `CLAUDE_PID`, when it is a pid above 1.
    pub pid: Option<i32>,
    /// `CLAUDE_CODE_SESSION_ID`.
    pub session: Option<String>,
}

/// The one value of the environment entries `NAME=value` whose value `fits`, or `None` when there are none or two
/// different ones.
fn only<'a>(env: &[&'a str], name: &str, fits: impl Fn(&str) -> bool) -> Option<&'a str> {
    let mut found: Option<&str> = None;
    for e in env {
        if let Some(v) = e.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
            if fits(v) {
                match found {
                    Some(f) if f != v => return None,
                    _ => found = Some(v),
                }
            }
        }
    }
    found
}

/// The environment entries `NAME=value` in the raw `KERN_PROCARGS2` answer.
fn environment(raw: &[u8]) -> Option<Vec<&str>> {
    let argc = u32::from_ne_bytes(raw.get(..4)?.try_into().ok()?) as usize;
    let mut texts = raw[4..].split(|&b| b == 0);
    // The program path, then the empty texts that pad it, then `argc` arguments, then the environment.
    texts.next()?;
    Some(
        texts
            .skip_while(|t| t.is_empty())
            .skip(argc)
            .filter_map(|t| std::str::from_utf8(t).ok())
            .collect(),
    )
}

/// The label of the launchd job that runs a process, from `XPC_SERVICE_NAME` in its environment: launchd sets it to
/// the job's label for the job and everything the job starts (`launchctl list` gives the same labels). `0` and
/// empty mean no job; a label holds no space or control character.
pub fn parse_job(raw: &[u8]) -> Option<String> {
    let env = environment(raw)?;
    let label = only(&env, "XPC_SERVICE_NAME", |v| {
        v != "0" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic())
    })?;
    Some(label.to_string())
}

/// The job label of each process that has one, read from the kernel with no program started in place of
/// `launchctl list`. A process of another owner is not readable and is left out.
pub fn launchd_jobs(procs: &[Process]) -> HashMap<i32, String> {
    procs
        .iter()
        .filter_map(|p| Some((p.pid, parse_job(&sys::pid_args(p.pid)?)?)))
        .collect()
}

/// The marks in the raw `KERN_PROCARGS2` answer (`sys::pid_args`), or `None` when the process has neither.
pub fn parse_marks(raw: &[u8]) -> Option<SessionMarks> {
    let env = environment(raw)?;
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    let word = |v: &str| {
        !v.is_empty()
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let pid = only(&env, "CLAUDE_PID", digits)
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|p| *p > 1);
    let session = only(&env, "CLAUDE_CODE_SESSION_ID", word).map(str::to_string);
    (pid.is_some() || session.is_some()).then_some(SessionMarks { pid, session })
}

/// The session marks of each process that has one, read from the kernel with no program started. A process of
/// another owner is not readable and is left out, as `ps -E` shows an ordinary user only their own.
pub fn session_marks(procs: &[Process]) -> HashMap<i32, SessionMarks> {
    procs
        .iter()
        .filter_map(|p| Some((p.pid, parse_marks(&sys::pid_args(p.pid)?)?)))
        .collect()
}

/// The owner of one process.
pub fn owner_of_process(_process: &Process) -> OwnerAnswer {
    OwnerAnswer::Unknown
}

/// The owner of one folder.
pub fn owner_of_folder(_folder: &Folder) -> OwnerAnswer {
    OwnerAnswer::Unknown
}

/// What git says about one folder, read without starting a program.
pub fn git_of_folder(_folder: &Folder) -> GitAnswer {
    GitAnswer::Unknown
}

/// The session marks of one process: the Claude process number and the session id; either may be missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMarks {
    pub pid: Option<i32>,
    pub session: Option<String>,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `ps` start time ("Thu Dec 25 10:00:05 2026", local time) as milliseconds since the epoch, given the local offset
/// from UTC in seconds. `None` when the text does not read.
pub fn lstart_ms(text: &str, utc_offset_s: i64) -> Option<i64> {
    let w: Vec<&str> = text.split_whitespace().collect();
    if w.len() != 5 {
        return None;
    }
    let month = MONTHS.iter().position(|m| *m == w[1])? as i64 + 1;
    let day: i64 = w[2].parse().ok()?;
    let year: i64 = w[4].parse().ok()?;
    let t: Vec<i64> = w[3]
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    if t.len() != 3 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + t[0] * 3600 + t[1] * 60 + t[2]) - utc_offset_s) * 1000)
}

/// The one value of `NAME=<value>` found in the environment text, each preceded by a space and ended by a space or
/// the end. Two different answers count as none.
fn only_mark(env: &str, name: &str, value_ok: impl Fn(char) -> bool) -> Option<String> {
    let key = format!(" {name}=");
    let mut found: Vec<&str> = Vec::new();
    let mut from = 0;
    while let Some(at) = env[from..].find(&key) {
        let start = from + at + key.len();
        let rest = &env[start..];
        let end = rest.find(' ').unwrap_or(rest.len());
        let value = &rest[..end];
        if !value.is_empty() && value.chars().all(&value_ok) && !found.contains(&value) {
            found.push(value);
        }
        from = start;
    }
    if found.len() == 1 {
        Some(found[0].to_string())
    } else {
        None
    }
}

/// The first `n` words of `s` and the text after them (its leading spaces kept out); `None` when there are fewer.
fn take_words(s: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut words = Vec::with_capacity(n);
    let mut rest = s.trim_start();
    for _ in 0..n {
        let end = rest.find(char::is_whitespace)?;
        words.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((words, rest))
}

/// The session marks of each process, from `ps -E` lines of "pid start command environment" (port of `parseOwners`
/// in `src/virama.mjs`). Only what follows the known command line is read, and only the two names; a line is taken
/// only when its start (within two seconds) and its command are those of the record, so a reused pid is never given
/// another's marks. Returns pairs in line order.
pub fn parse_owners(text: &str, procs: &[Process], utc_offset_s: i64) -> Vec<(i32, SessionMarks)> {
    let mut out: Vec<(i32, SessionMarks)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((pid_text, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = pid_text.parse::<i32>() else {
            continue;
        };
        let rest = rest.trim_start();
        // The start time is five words: weekday, month, day, time, year (a day under ten has two spaces before it).
        let Some((head, command_env)) = take_words(rest, 5) else {
            continue;
        };
        let Some(p) = procs.iter().find(|p| p.pid == pid) else {
            continue;
        };
        let Some(started) = lstart_ms(&head.join(" "), utc_offset_s) else {
            continue;
        };
        let command_env = command_env.trim_start();
        let Some(env) = command_env.strip_prefix(p.command.as_str()) else {
            continue;
        };
        if (started - p.started_ms).abs() > 2000 || !env.starts_with(' ') {
            continue;
        }
        let claude = only_mark(env, "CLAUDE_PID", |c| c.is_ascii_digit())
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|n| *n > 1);
        let session = only_mark(env, "CLAUDE_CODE_SESSION_ID", |c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '-'
        });
        if claude.is_some() || session.is_some() {
            let marks = SessionMarks {
                pid: claude,
                session,
            };
            match out.iter_mut().find(|(k, _)| *k == pid) {
                Some(slot) => slot.1 = marks,
                None => out.push((pid, marks)),
            }
        }
    }
    out
}

fn push_new(pid: i32, out: &mut Vec<i32>) -> bool {
    if out.contains(&pid) {
        false
    } else {
        out.push(pid);
        true
    }
}

/// The pids whose environments are read first: each chosen root, every process above it up to the top, and every
/// process below it. Chosen before any environment is read, so a reader reads these and no other own process.
/// Sorted and without repeats.
pub fn chosen_pids(procs: &[Process], roots: &[i32]) -> Vec<i32> {
    let mut out: Vec<i32> = Vec::new();
    for &root in roots {
        // Above: follow ppid until the top, a missing process or a loop.
        let mut at = root;
        push_new(at, &mut out);
        while let Some(up) = procs.iter().find(|p| p.pid == at).map(|p| p.ppid) {
            if up <= 1 || !push_new(up, &mut out) {
                break;
            }
            at = up;
        }
        // Below: every process whose chain of parents reaches the root.
        let mut todo = vec![root];
        while let Some(parent) = todo.pop() {
            for q in procs.iter().filter(|q| q.ppid == parent && q.pid != parent) {
                if push_new(q.pid, &mut out) {
                    todo.push(q.pid);
                }
            }
        }
    }
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape the kernel gives: count, path, zero padding, arguments, environment.
    fn raw(argv: &[&str], env: &[&str]) -> Vec<u8> {
        let mut b = (argv.len() as u32).to_ne_bytes().to_vec();
        b.extend(b"/bin/tool\0\0\0\0");
        for t in argv.iter().chain(env) {
            b.extend(t.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn the_marks_are_read_from_the_environment_only() {
        let got = parse_marks(&raw(
            &["tool", "CLAUDE_PID=9"],
            &["A=1", "CLAUDE_PID=42", "CLAUDE_CODE_SESSION_ID=ab-12_c"],
        ));
        assert_eq!(
            got,
            Some(SessionMarks {
                pid: Some(42),
                session: Some("ab-12_c".into())
            })
        );
        assert_eq!(
            parse_marks(&raw(&["tool"], &["A=1", "CLAUDE_PID_X=5"])),
            None
        );
    }

    #[test]
    fn two_different_values_count_as_none_and_a_repeat_counts_once() {
        let two = raw(
            &["t"],
            &["CLAUDE_PID=5", "CLAUDE_PID=6", "CLAUDE_CODE_SESSION_ID=s"],
        );
        assert_eq!(
            parse_marks(&two),
            Some(SessionMarks {
                pid: None,
                session: Some("s".into())
            })
        );
        let same = raw(&["t"], &["CLAUDE_PID=5", "CLAUDE_PID=5"]);
        assert_eq!(parse_marks(&same).unwrap().pid, Some(5));
        // The pid must be above 1 and all digits; the session is word characters and dashes.
        assert_eq!(parse_marks(&raw(&["t"], &["CLAUDE_PID=1"])), None);
        assert_eq!(parse_marks(&raw(&["t"], &["CLAUDE_PID=4x"])), None);
        assert_eq!(
            parse_marks(&raw(&["t"], &["CLAUDE_CODE_SESSION_ID=a b"])),
            None
        );
    }

    #[test]
    fn the_job_label_is_read_from_the_service_name() {
        let job = raw(&["t"], &["A=1", "XPC_SERVICE_NAME=com.example.job"]);
        assert_eq!(parse_job(&job).as_deref(), Some("com.example.job"));
        assert_eq!(parse_job(&raw(&["t"], &["XPC_SERVICE_NAME=0"])), None);
        assert_eq!(parse_job(&raw(&["t"], &["XPC_SERVICE_NAME="])), None);
        assert_eq!(parse_job(&raw(&["t"], &["XPC_SERVICE_NAME=a b"])), None);
        assert_eq!(parse_job(&raw(&["XPC_SERVICE_NAME=x"], &["A=1"])), None);
        let two = raw(&["t"], &["XPC_SERVICE_NAME=a", "XPC_SERVICE_NAME=b"]);
        assert_eq!(parse_job(&two), None);
        assert_eq!(parse_job(&[]), None);
    }

    #[test]
    fn a_short_or_cut_off_answer_is_no_mark() {
        assert_eq!(parse_marks(&[]), None);
        assert_eq!(parse_marks(&[1, 0]), None);
        assert_eq!(parse_marks(&raw(&["t"], &[])), None);
    }

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn only_the_chosen_runs_and_their_neighbours_are_read() {
        // 1 launchd; 10 shell > 11 run > 12 child; 20 unrelated shell > 21 unrelated child.
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 11), p(20, 1), p(21, 20)];
        assert_eq!(chosen_pids(&procs, &[11]), vec![10, 11, 12]);
        assert_eq!(chosen_pids(&procs, &[]), Vec::<i32>::new());
        assert_eq!(chosen_pids(&procs, &[11, 12]), vec![10, 11, 12]);
    }

    #[test]
    fn a_parent_loop_ends() {
        let procs = [p(5, 6), p(6, 5)];
        assert_eq!(chosen_pids(&procs, &[5]), vec![5, 6]);
    }
}
