//! Part 2 (owners): who owns each process and folder. A port of `src/owners/` of the Node engine, which stays the
//! reference: every reader answers `Yes` (its session is over), `No` with why (it is live or paused) or `NotMine`, and
//! the shared cases (`test/owner-cases/owners.json`) say the same for both engines. A reader that cannot read its records
//! gives an `OwnerError`, and the judge then keeps the item.
//!
//! The readers only read. Starting an owner command and reading a board's SQLite file are left to the caller, who
//! hands the answer in (`command`, `board`); the preview never starts a program (`tests/no_harm.rs`).
//!
//! The process readers (session marks and launchd jobs) read the environment of chosen processes only: `chosen_pids`
//! names them first, and nothing else is read.

use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};
use std::collections::{HashMap, HashSet};
use std::fs;

pub mod board;
pub mod command;
pub mod desktop;
pub mod headless;
pub mod process;
pub mod transcripts;

/// What one owner reader says of one item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The owner's session is over; `why` is set by the readers that name a reason.
    Yes(Option<String>),
    /// A live or paused owner keeps it, and why.
    No(String),
    NotMine,
}

impl Answer {
    pub fn no(why: &str) -> Answer {
        Answer::No(why.to_string())
    }

    pub fn yes() -> Answer {
        Answer::Yes(None)
    }

    pub fn yes_because(why: &str) -> Answer {
        Answer::Yes(Some(why.to_string()))
    }

    /// The answer as the cases write it: `yes`, `no` or `not mine`.
    pub fn word(&self) -> &'static str {
        match self {
            Answer::Yes(_) => "yes",
            Answer::No(_) => "no",
            Answer::NotMine => "not mine",
        }
    }

    pub fn why(&self) -> Option<&str> {
        match self {
            Answer::Yes(why) => why.as_deref(),
            Answer::No(why) => Some(why),
            Answer::NotMine => None,
        }
    }
}

/// An item to ask about: a folder (`path`, and its session `id` or short scratch number when a rule knows them) or
/// a process (`pid`, and the `session_pid` it ran under).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub id: Option<String>,
    pub short_scratch: Option<String>,
    pub pid: Option<i32>,
    pub session_pid: Option<i32>,
}

/// A reader could not read its records. The judge keeps every item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerError(pub String);

impl OwnerError {
    pub fn new(why: &str) -> OwnerError {
        OwnerError(why.to_string())
    }
}

/// `p` without trailing slashes, spelled as the platform compares paths (lower case on a Mac).
pub fn path_key(p: &str) -> String {
    let t = p.trim_end_matches('/');
    if cfg!(target_os = "macos") {
        t.to_lowercase()
    } else {
        t.to_string()
    }
}

/// The path keys of `p`: its own, and the resolved one when the path exists and resolves elsewhere.
pub fn path_keys(p: &str) -> Vec<String> {
    let mut keys = vec![path_key(p)];
    if let Ok(real) = fs::canonicalize(p.trim_end_matches('/')) {
        if let Some(real) = real.to_str() {
            keys.push(path_key(real));
        }
    }
    keys
}

/// True when `child` is strictly inside `root`.
pub fn is_inside(child: &str, root: &str) -> bool {
    child.len() > root.len() && child.starts_with(root) && child.as_bytes()[root.len()] == b'/'
}

/// True when `p` is `root` or inside it.
pub fn within(p: &str, root: &str) -> bool {
    p == root || is_inside(p, root)
}

/// `dir` with one trailing slash, as a folder's files are named.
pub fn under(dir: &str) -> String {
    format!("{}/", dir.trim_end_matches('/'))
}

/// The owner of one process. The engine wires the readers in a later step; until then it knows nothing.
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

/// The arguments and the environment of one process, from a `kern.procargs2` buffer: a count `argc`, the program
/// path, NUL padding, `argc` arguments, then the environment, each NUL-ended. `None` for a buffer that is cut short.
pub fn parse_procargs2(buf: &[u8]) -> Option<(Vec<String>, Vec<String>)> {
    let argc = u32::from_ne_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let mut parts = buf.get(4..)?.split(|b| *b == 0);
    // The program path, then the empty strings of the padding.
    parts.next()?;
    let mut rest = parts.skip_while(|s| s.is_empty());
    let text = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
    let args: Vec<String> = rest.by_ref().take(argc).map(text).collect();
    if args.len() < argc {
        return None;
    }
    let env = rest.take_while(|s| !s.is_empty()).map(text).collect();
    Some((args, env))
}

/// The environment of one process, or `None` when the kernel will not say (another user's process, or one that ended).
fn environment_of(pid: i32) -> Option<Vec<String>> {
    parse_procargs2(&crate::sys::procargs2_raw(pid)?).map(|(_, env)| env)
}

/// The value of a variable that is set exactly once, or the same each time; two different values count as none.
fn only_value(env: &[String], name: &str) -> Option<String> {
    let mut found: Option<&str> = None;
    for v in env
        .iter()
        .filter_map(|e| e.strip_prefix(name)?.strip_prefix('='))
    {
        match found {
            Some(f) if f != v => return None,
            _ => found = Some(v),
        }
    }
    found.map(str::to_string)
}

/// The session a process was started by, read from its environment (`virama.mjs parseOwners`): the session process
/// (`CLAUDE_PID`, above 1) and the session id (`CLAUDE_CODE_SESSION_ID`, letters, digits, dash and underscore).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMark {
    pub pid: Option<i32>,
    pub session: Option<String>,
}

/// The marks in one environment; `None` when it holds neither.
pub fn marks_in(env: &[String]) -> Option<SessionMark> {
    let pid = only_value(env, "CLAUDE_PID")
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|p| *p > 1);
    let session = only_value(env, "CLAUDE_CODE_SESSION_ID").filter(|v| {
        !v.is_empty()
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    (pid.is_some() || session.is_some()).then_some(SessionMark { pid, session })
}

/// The session marks of the chosen processes, by pid. Only a chosen process is read, and only when it is the process
/// the list named: its start time is read again after the environment, and a process the number was reused by is
/// dropped. A process whose environment cannot be read has no entry (the caller keeps it).
pub fn session_marks(procs: &[Process], chosen: &[i32]) -> HashMap<i32, SessionMark> {
    let want: HashSet<i32> = chosen.iter().copied().collect();
    let mut out = HashMap::new();
    for p in procs.iter().filter(|p| want.contains(&p.pid)) {
        let Some(env) = environment_of(p.pid) else {
            continue;
        };
        if !crate::readings::process(p.pid).is_some_and(|now| now.started_ms == p.started_ms) {
            continue;
        }
        if let Some(mark) = marks_in(&env) {
            out.insert(p.pid, mark);
        }
    }
    out
}

/// What launchd's name for a process says (`XPC_SERVICE_NAME`, which launchd sets in the environment of every job it
/// starts and of what the job starts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobAnswer {
    /// launchd runs it, or it is below a job; `label` is the job's name.
    Job { label: String },
    /// Its environment says no job started it.
    NotJob,
    /// The environment could not be read; the caller keeps the process.
    Unknown,
}

/// The answer for one environment: a label other than empty or `0` names a job.
pub fn job_in(env: &[String]) -> JobAnswer {
    match only_value(env, "XPC_SERVICE_NAME") {
        Some(label) if !label.is_empty() && label != "0" => JobAnswer::Job { label },
        _ => JobAnswer::NotJob,
    }
}

/// The launchd answer for each chosen process. A job's children carry its name, so a process below a job reads as a
/// job too, which is the answer the Node engine gives by walking up the parents; no parent is read for it.
pub fn launchd_jobs(procs: &[Process], chosen: &[i32]) -> HashMap<i32, JobAnswer> {
    let want: HashSet<i32> = chosen.iter().copied().collect();
    procs
        .iter()
        .filter(|p| want.contains(&p.pid))
        .map(|p| {
            let answer = environment_of(p.pid).map_or(JobAnswer::Unknown, |env| job_in(&env));
            (p.pid, answer)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn buffer(argc: u32, path: &str, args: &[&str], vars: &[&str]) -> Vec<u8> {
        let mut b = argc.to_ne_bytes().to_vec();
        b.extend(path.bytes());
        b.extend([0, 0, 0]);
        for s in args.iter().chain(vars) {
            b.extend(s.bytes());
            b.push(0);
        }
        b
    }

    fn p(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    fn proc(pid: i32, started_ms: i64) -> Process {
        Process {
            pid,
            started_ms,
            ..Process::default()
        }
    }

    #[test]
    fn a_captured_buffer_gives_its_arguments_and_environment() {
        let buf = buffer(2, "/bin/tool", &["tool", "-x"], &["A=1", "CLAUDE_PID=77"]);
        let (args, vars) = parse_procargs2(&buf).unwrap();
        assert_eq!(args, ["tool", "-x"]);
        assert_eq!(vars, ["A=1", "CLAUDE_PID=77"]);
    }

    #[test]
    fn a_cut_or_empty_buffer_gives_nothing() {
        assert!(parse_procargs2(&[]).is_none());
        assert!(parse_procargs2(&buffer(3, "/bin/tool", &["tool"], &[])).is_none());
    }

    #[test]
    fn marks_need_one_clean_value() {
        let m = marks_in(&env(&["CLAUDE_PID=77", "CLAUDE_CODE_SESSION_ID=ab-12_c"])).unwrap();
        assert_eq!(m.pid, Some(77));
        assert_eq!(m.session.as_deref(), Some("ab-12_c"));
        let two = env(&[
            "CLAUDE_PID=77",
            "CLAUDE_PID=78",
            "CLAUDE_CODE_SESSION_ID=s1",
        ]);
        let m = marks_in(&two).unwrap();
        assert_eq!((m.pid, m.session.as_deref()), (None, Some("s1")));
        assert_eq!(marks_in(&env(&["CLAUDE_PID=1"])), None);
        assert_eq!(marks_in(&env(&["CLAUDE_PID=7x"])), None);
        assert_eq!(marks_in(&env(&["CLAUDE_CODE_SESSION_ID=a b"])), None);
        assert_eq!(marks_in(&env(&["XCLAUDE_PID=77", "PATH=/bin"])), None);
        let same = env(&["CLAUDE_PID=77", "CLAUDE_PID=77"]);
        assert_eq!(marks_in(&same).unwrap().pid, Some(77));
    }

    #[test]
    fn a_job_label_is_anything_but_empty_or_zero() {
        let label = |v: &str| job_in(&env(&[&format!("XPC_SERVICE_NAME={v}")]));
        assert_eq!(label("0"), JobAnswer::NotJob);
        assert_eq!(label(""), JobAnswer::NotJob);
        assert_eq!(
            label("com.example.job"),
            JobAnswer::Job {
                label: "com.example.job".into()
            }
        );
        assert_eq!(job_in(&env(&["PATH=/bin"])), JobAnswer::NotJob);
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

    #[test]
    fn nothing_outside_the_chosen_list_is_read() {
        let me = std::process::id() as i32;
        let list = [proc(me, 1), proc(i32::MAX - 1, 1)];
        assert!(session_marks(&list, &[]).is_empty());
        assert!(launchd_jobs(&list, &[]).is_empty());
        let jobs = launchd_jobs(&list, &[i32::MAX - 1]);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[&(i32::MAX - 1)], JobAnswer::Unknown);
    }
}
