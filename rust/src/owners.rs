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
    let t: Vec<i64> = w[3].split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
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
            let marks = SessionMarks { pid: claude, session };
            match out.iter_mut().find(|(k, _)| *k == pid) {
                Some(slot) => slot.1 = marks,
                None => out.push((pid, marks)),
            }
        }
    }
    out
}
