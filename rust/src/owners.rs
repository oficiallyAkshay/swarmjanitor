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

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The session marks of one process: the Claude process number and the session id; the missing one is `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marks {
    pub pid: Option<i64>,
    pub session: Option<String>,
}

/// How long the reader waits for `ps`, as the Node reader does (`READ_TIMEOUT_MS`).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

pub(crate) fn field<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let end = rest.find(char::is_whitespace)?;
    let f = &rest[..end];
    *rest = rest[end..].trim_start();
    Some(f)
}

/// Splits "pid Www Mmm dd hh:mm:ss yyyy rest" into the pid, the start in ms (read as UTC: the reader runs `ps` with
/// `TZ=UTC`) and the rest of the line.
pub(crate) fn split_line(line: &str) -> Option<(i32, i64, &str)> {
    // `ps` pads a day under 10 with a second space, so read fields by whitespace and keep the tail.
    let mut rest = line.trim_start();
    let rest = &mut rest;
    let pid: i32 = field(rest)?.parse().ok()?;
    field(rest)?; // weekday
    let mon = field(rest)?;
    let day: i64 = field(rest)?.parse().ok()?;
    let clock = field(rest)?;
    let year: i64 = field(rest)?.parse().ok()?;
    let m = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
        .iter()
        .position(|n| *n == mon)? as i64
        + 1;
    let mut t = clock.split(':').map(|x| x.parse::<i64>().ok());
    let (h, mi, s) = (t.next()??, t.next()??, t.next()??);
    let secs = days_from_civil(year, m, day) * 86_400 + h * 3600 + mi * 60 + s;
    Some((pid, secs * 1000, *rest))
}

/// The value of `NAME=value` where the value is made of `ok` characters, kept only when every such mark in `env`
/// gives the same answer (two different answers count as none).
fn only(env: &str, name: &str, ok: impl Fn(char) -> bool) -> Option<String> {
    let key = format!(" {name}=");
    let mut found: Option<&str> = None;
    let mut from = 0;
    // The environment starts right after the command and a space, so the first mark has its space before it.
    let padded = format!(" {env}");
    while let Some(i) = padded[from..].find(&key) {
        let start = from + i + key.len();
        let val = &padded[start..];
        let end = val.find(|c: char| !ok(c)).unwrap_or(val.len());
        from = start;
        if end == 0 || !(end == val.len() || val.as_bytes()[end] == b' ') {
            continue;
        }
        match found {
            Some(f) if f != &val[..end] => return None,
            _ => found = Some(&val[..end]),
        }
    }
    found.map(str::to_string)
}

/// Marks of one `ps -E` line when it is the record of `p`: its start is within two seconds and its command is the
/// record's, so a reused number never gets another process's marks. Only what follows the command is read.
fn marks_of(line: &str, by_pid: &HashMap<i32, &Process>) -> Option<(i32, Marks)> {
    let (pid, started, tail) = split_line(line)?;
    let p = by_pid.get(&pid)?;
    if (started - p.started_ms).abs() > 2000 {
        return None;
    }
    let env = tail.strip_prefix(p.command.as_str())?.strip_prefix(' ')?;
    let num = only(env, "CLAUDE_PID", |c| c.is_ascii_digit()).and_then(|v| v.parse::<i64>().ok());
    let pid_mark = num.filter(|n| *n > 1);
    let session = only(env, "CLAUDE_CODE_SESSION_ID", |c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (pid_mark.is_some() || session.is_some()).then_some((pid, Marks { pid: pid_mark, session }))
}

/// The marks of each process, from `ps -E` lines of "pid start command environment".
pub fn parse_owners(text: &str, procs: &[Process]) -> HashMap<i32, Marks> {
    let by_pid: HashMap<i32, &Process> = procs.iter().map(|p| (p.pid, p)).collect();
    text.lines().filter_map(|l| marks_of(l, &by_pid)).collect()
}

/// Runs `ps` and reads its lines one at a time, so the whole environment of every process is never held at once.
/// `None` when `ps` cannot start, ends badly, or takes longer than `READ_TIMEOUT` (then nothing is claimed).
pub fn read_owners(procs: &[Process]) -> Option<HashMap<i32, Marks>> {
    if procs.is_empty() {
        return Some(HashMap::new());
    }
    let program = if cfg!(target_os = "macos") { "/bin/ps" } else { "ps" };
    let mut child = Command::new(program)
        .args(["-Eaxww", "-o", "pid=,lstart=,command="])
        .env("TZ", "UTC")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let by_pid: HashMap<i32, &Process> = procs.iter().map(|p| (p.pid, p)).collect();
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut out = HashMap::new();
    let mut ok = true;
    let mut lines = BufReader::new(child.stdout.take()?).split(b'\n');
    while let Some(Ok(raw)) = lines.next() {
        if Instant::now() > deadline {
            ok = false;
            break;
        }
        if let Some((pid, m)) = marks_of(&String::from_utf8_lossy(&raw), &by_pid) {
            out.insert(pid, m);
        }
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

    const T1: &str = "Mon Dec 21 10:00:00 2026";
    const T3: &str = "Mon Dec 21 10:05:00 2026";

    fn proc(pid: i32, command: &str) -> Process {
        Process {
            pid,
            started_ms: days_from_civil(2026, 12, 21) * 86_400_000 + 36_000_000,
            command: command.to_string(),
            ..Process::default()
        }
    }

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn marks_come_from_the_environment_only() {
        let procs: Vec<Process> = (10..=16)
            .map(|pid| proc(pid, if pid == 11 { "node --test CLAUDE_PID=5" } else { "node --test" }))
            .collect();
        let text = [
            format!("   10 {T1}     node --test PATH=/bin CLAUDE_CODE_SESSION_ID=abc-1 CLAUDE_PID=42 X=1"),
            format!("11 {T1} node --test CLAUDE_PID=5 PATH=/bin"),
            format!("12 {T1} node --test NOTE=see CLAUDE_PID=7 CLAUDE_PID=42"),
            format!("13 {T3} node --test CLAUDE_PID=42"),
            format!("14 {T1} node other CLAUDE_PID=42"),
            format!("15 {T1} node --test CLAUDE_CODE_SESSION_ID=xyz-2"),
            format!("16 {T1} node --test CLAUDE_PID=5 PATH=/bin"),
        ]
        .join("\n");
        let out = parse_owners(&text, &procs);
        let mut got: Vec<_> = out.into_iter().collect();
        got.sort_by_key(|(k, _)| *k);
        assert_eq!(
            got,
            vec![
                (10, Marks { pid: Some(42), session: Some("abc-1".into()) }),
                (15, Marks { pid: None, session: Some("xyz-2".into()) }),
                (16, Marks { pid: Some(5), session: None }),
            ]
        );
    }

    #[test]
    fn a_day_under_ten_is_padded_by_ps() {
        let mut p = proc(7, "x");
        p.started_ms = days_from_civil(2026, 12, 5) * 86_400_000 + 36_000_000;
        let out = parse_owners("7 Sat Dec  5 10:00:00 2026 x CLAUDE_PID=9", &[p]);
        assert_eq!(out[&7].pid, Some(9));
    }

    #[test]
    fn the_live_reader_runs_and_never_claims_an_unknown_process() {
        let me = Process { pid: std::process::id() as i32, command: "no-such-command".into(), ..Process::default() };
        if let Some(out) = read_owners(&[me]) {
            assert!(out.is_empty());
        }
        assert_eq!(read_owners(&[]), Some(HashMap::new()));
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
