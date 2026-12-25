//! Part 2 (owners): who owns each process and folder. No body yet: it never says anyone owns an item,
//! and `Unknown` keeps the item.

use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};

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

// ── session marks, read from the environment of each process (port of `parseOwners` in `src/virama.mjs`) ──

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long the reader waits for `ps`, as the Node reader does (`READ_TIMEOUT_MS`).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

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

pub(crate) fn field<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let end = rest.find(char::is_whitespace)?;
    let f = &rest[..end];
    *rest = rest[end..].trim_start();
    Some(f)
}

/// Splits "pid Www Mmm dd hh:mm:ss yyyy rest" into the pid, the start in ms (read as UTC: the reader runs `ps` with
/// `TZ=UTC`) and the rest of the line. `ps` pads a day under 10 with a second space, so fields are read by whitespace.
pub(crate) fn split_line(line: &str) -> Option<(i32, i64, &str)> {
    let (head, rest) = take_words(line, 6)?;
    let started = lstart_ms(&head[1..].join(" "), 0)?;
    Some((head[0].parse().ok()?, started, rest))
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

/// Runs `ps` and reads its lines one at a time, so the whole environment of every process is never held at once.
/// `None` when `ps` cannot start, ends badly, or takes longer than `READ_TIMEOUT` (then nothing is claimed).
pub fn read_owners(procs: &[Process]) -> Option<Vec<(i32, SessionMarks)>> {
    if procs.is_empty() {
        return Some(Vec::new());
    }
    let program = if cfg!(target_os = "macos") { "/bin/ps" } else { "ps" };
    let mut child = Command::new(program)
        .args(["-Eaxww", "-o", "pid=,lstart=,command="])
        .env("TZ", "UTC")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut out: Vec<(i32, SessionMarks)> = Vec::new();
    let mut ok = true;
    let mut lines = BufReader::new(child.stdout.take()?).split(b'\n');
    while let Some(Ok(raw)) = lines.next() {
        if Instant::now() > deadline {
            ok = false;
            break;
        }
        // `ps` ran with `TZ=UTC`, so the offset is 0.
        out.extend(parse_owners(&String::from_utf8_lossy(&raw), procs, 0));
    }
    if !ok {
        let _ = child.kill();
    }
    let status = child.wait().ok()?;
    (ok && status.success()).then_some(out)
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

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn the_live_reader_runs_and_never_claims_an_unknown_process() {
        let me = Process { pid: std::process::id() as i32, command: "no-such-command".into(), ..Process::default() };
        if let Some(out) = read_owners(&[me]) {
            assert!(out.is_empty());
        }
        assert_eq!(read_owners(&[]), Some(Vec::new()));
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
