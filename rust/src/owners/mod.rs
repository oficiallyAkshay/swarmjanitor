//! Part 2 (owners): who owns each process and folder. A port of `src/owners/` of the Node engine, which stays the
//! reference: every reader answers `Yes` (its session is over), `No` with why (it is live or paused) or `NotMine`, and
//! the shared cases (`test/owner-cases/owners.json`) say the same for both engines. A reader that cannot read its records
//! gives an `OwnerError`, and the judge then keeps the item.
//!
//! The readers only read. Starting an owner command and reading a board's SQLite file are left to the caller, who
//! hands the answer in (`command`, `board`); the preview never starts a program (`tests/no_harm.rs`).

use crate::settings::OwnerSettings;
use crate::sys;
use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};
use std::collections::HashMap;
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

/// How an owner command is started: its program and arguments, the item's path and the session id; it gives what
/// the command printed. The loop passes `command::run_command`; a test passes a fake.
pub type Run<'a> = dyn Fn(&[String], &str, &str) -> Result<String, String> + 'a;

/// The owner readers the user names in `settings.json`: each board and each owner command. Asked alone they leave the
/// owner unknown when all say `not mine`; `OwnerSet` adds the desktop and headless readers in front of them.
#[derive(Default)]
pub struct NamedOwners {
    board: Option<board::BoardOwner>,
    commands: Vec<Vec<String>>,
    unreadable: Option<String>,
}

impl NamedOwners {
    /// Reads the records file of each board once. A board that cannot be read makes every answer `Unknown`, as the
    /// Node engine keeps every item when a reader cannot load.
    pub fn new(settings: &OwnerSettings) -> NamedOwners {
        let mut boards = Vec::new();
        let mut unreadable = None;
        for b in &settings.boards {
            match board::Board::from_file(&b.db, &b.worktrees, b.work.as_deref()) {
                Ok(read) => boards.push(read),
                Err(e) => {
                    unreadable = Some(e.0);
                    break;
                }
            }
        }
        NamedOwners {
            board: (!boards.is_empty()).then(|| board::BoardOwner::new(&boards)),
            commands: settings.owner_commands.clone(),
            unreadable,
        }
    }

    /// Why a board could not be read, when one could not.
    pub fn unreadable(&self) -> Option<&str> {
        self.unreadable.as_deref()
    }

    /// What the named readers say of `item`: one `no` keeps it (`Mine`), a `yes` with no `no` says `Over`, and a
    /// reader that fails, or readers that all say `not mine`, leave it `Unknown`.
    pub fn ask(&self, item: &Item, run: &Run) -> OwnerAnswer {
        self.ask_after(item, run, None)
    }

    /// As `ask`, after readers that already said `yes` (`over` names the first of them).
    pub fn ask_after(&self, item: &Item, run: &Run, over: Option<String>) -> OwnerAnswer {
        if self.unreadable.is_some() {
            return OwnerAnswer::Unknown;
        }
        let mut over = over;
        if let Some(b) = &self.board {
            match b.ask(item) {
                Answer::No(_) => return mine("board"),
                Answer::Yes(_) => over = Some("board".to_string()),
                Answer::NotMine => {}
            }
        }
        for (i, argv) in self.commands.iter().enumerate() {
            let name = format!("command {}", i + 1);
            match command::ask_command(&|p, id| run(argv, p, id), &item.path, item.id.as_deref()) {
                Err(_) => return OwnerAnswer::Unknown,
                Ok(Answer::No(_)) => return mine(&name),
                Ok(Answer::Yes(_)) => {
                    over.get_or_insert(name);
                }
                Ok(Answer::NotMine) => {}
            }
        }
        match over {
            Some(who) => OwnerAnswer::Over { who },
            None => OwnerAnswer::Unknown,
        }
    }
}

fn mine(who: &str) -> OwnerAnswer {
    OwnerAnswer::Mine {
        who: who.to_string(),
    }
}

fn start(argv: &[String], path: &str, id: &str) -> Result<String, String> {
    command::run_command(argv, path, id, command::TIMEOUT)
}

/// The owner of one process, asked of the named readers with its command as the path.
pub fn owner_of_process(named: &NamedOwners, process: &Process) -> OwnerAnswer {
    let item = Item {
        path: process.command.clone(),
        pid: Some(process.pid),
        ..Item::default()
    };
    named.ask(&item, &start)
}

/// The owner of one folder, asked of the named readers.
pub fn owner_of_folder(named: &NamedOwners, folder: &Folder) -> OwnerAnswer {
    let item = Item {
        path: folder.path.clone(),
        ..Item::default()
    };
    named.ask(&item, &start)
}

/// What git says about one folder, read without starting a program.
pub fn git_of_folder(_folder: &Folder) -> GitAnswer {
    GitAnswer::Unknown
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

/// An owner reader that can be asked about one item.
pub trait Reader {
    fn ask_item(&mut self, item: &Item) -> Answer;
}

impl Reader for desktop::DesktopOwner {
    fn ask_item(&mut self, item: &Item) -> Answer {
        self.ask(item)
    }
}

impl Reader for headless::HeadlessOwner {
    fn ask_item(&mut self, item: &Item) -> Answer {
        self.ask(item)
    }
}

impl Reader for board::BoardOwner {
    fn ask_item(&mut self, item: &Item) -> Answer {
        self.ask(item)
    }
}

/// The owner of one folder read from every reader, as the Node judge reads them: any reader that says `No` makes the
/// owner alive; else any `Yes` makes it over; else no reader claims it. `item` names the folder and, when a rule
/// knows them, its session id and short scratch number.
pub fn owner_from_readers(readers: &mut [&mut dyn Reader], item: &Item) -> OwnerAnswer {
    let mut over: Option<String> = None;
    for r in readers.iter_mut() {
        match r.ask_item(item) {
            Answer::No(why) => return OwnerAnswer::Mine { who: why },
            Answer::Yes(why) => {
                over = over.or_else(|| Some(why.unwrap_or_else(|| "its session".into())))
            }
            Answer::NotMine => {}
        }
    }
    match over {
        Some(who) => OwnerAnswer::Over { who },
        None if readers.is_empty() => OwnerAnswer::Unknown,
        None => OwnerAnswer::NotMine,
    }
}

/// The processes of the list that `chosen_pids` names for these roots: the slice the session-mark and launchd-job
/// readers are handed, so no other process has its environment read.
pub fn chosen_processes(procs: &[Process], roots: &[i32]) -> Vec<Process> {
    let want = chosen_pids(procs, roots);
    procs
        .iter()
        .filter(|p| want.binary_search(&p.pid).is_ok())
        .cloned()
        .collect()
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
    fn only_the_chosen_runs_and_their_neighbours_are_read() {
        // 1 launchd; 10 shell > 11 run > 12 child; 20 unrelated shell > 21 unrelated child.
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 11), p(20, 1), p(21, 20)];
        assert_eq!(chosen_pids(&procs, &[11]), vec![10, 11, 12]);
        assert_eq!(chosen_pids(&procs, &[]), Vec::<i32>::new());
        assert_eq!(chosen_pids(&procs, &[11, 12]), vec![10, 11, 12]);
    }

    #[test]
    fn the_readers_are_handed_only_the_chosen_processes() {
        let procs = [p(1, 0), p(10, 1), p(11, 10), p(12, 11), p(20, 1), p(21, 20)];
        let got: Vec<i32> = chosen_processes(&procs, &[11])
            .iter()
            .map(|q| q.pid)
            .collect();
        assert_eq!(got, vec![10, 11, 12]);
        assert!(chosen_processes(&procs, &[]).is_empty());
    }

    #[test]
    fn a_parent_loop_ends() {
        let procs = [p(5, 6), p(6, 5)];
        assert_eq!(chosen_pids(&procs, &[5]), vec![5, 6]);
    }
}

/// Where the desktop and headless readers find their records.
#[derive(Debug, Clone, Default)]
pub struct OwnerPaths {
    pub sessions_dir: String,
    pub registry: Option<String>,
    pub headless_dir: String,
    pub history_dir: String,
}

impl OwnerPaths {
    /// The places the Node engine reads on a Mac, under `home`.
    pub fn of_home(home: &str) -> OwnerPaths {
        let home = home.trim_end_matches('/');
        let support = format!("{home}/Library/Application Support");
        OwnerPaths {
            sessions_dir: format!("{support}/Claude/claude-code-sessions"),
            registry: Some(format!("{support}/Claude/git-worktrees.json")),
            headless_dir: format!("{home}/.claude/sessions"),
            history_dir: format!("{home}/.claude/projects"),
        }
    }
}

type History = std::rc::Rc<std::cell::RefCell<transcripts::Transcripts>>;

/// The owner readers of one loop, as `loadOwners` of the Node engine: the desktop app's records, the headless
/// sessions, then the named boards and owner commands. What the readers keep between looks is kept here.
pub struct OwnerSet {
    named: NamedOwners,
    paths: Option<OwnerPaths>,
    desktop_cache: std::cell::RefCell<desktop::DesktopCache>,
    seen: std::cell::RefCell<std::collections::HashMap<String, Option<String>>>,
    history: std::cell::RefCell<Option<History>>,
}

/// The readers of one look. A reader that cannot read its records makes every answer `Unknown`.
pub struct OwnerLook<'a> {
    set: &'a OwnerSet,
    desktop: Option<desktop::DesktopOwner>,
    headless: Option<headless::HeadlessOwner>,
    unreadable: Option<String>,
}

impl OwnerSet {
    /// With no `paths` only the named readers ask.
    pub fn new(named: NamedOwners, paths: Option<OwnerPaths>) -> OwnerSet {
        OwnerSet {
            named,
            paths,
            desktop_cache: Default::default(),
            seen: Default::default(),
            history: Default::default(),
        }
    }

    /// Takes new named readers and paths for the next look; what the desktop and headless readers keep stays.
    pub fn reset(&mut self, named: NamedOwners, paths: Option<OwnerPaths>) {
        self.named = named;
        self.paths = paths;
    }

    /// Makes the readers ask the loop's own transcript reader, so what it keeps carries from look to look.
    pub fn share_history(&self, history: History) {
        *self.history.borrow_mut() = Some(history);
    }

    pub fn has_paths(&self) -> bool {
        self.paths.is_some()
    }

    /// Loads the desktop and headless readers once; `alive` says whether a process runs.
    pub fn look(&self, alive: &dyn Fn(i32) -> bool) -> OwnerLook<'_> {
        let mut look = OwnerLook {
            set: self,
            desktop: None,
            headless: None,
            unreadable: None,
        };
        let Some(p) = &self.paths else { return look };
        let history = self
            .history
            .borrow_mut()
            .get_or_insert_with(|| {
                std::rc::Rc::new(std::cell::RefCell::new(transcripts::Transcripts::new(
                    &p.history_dir,
                    None,
                )))
            })
            .clone();
        match desktop::DesktopOwner::new(
            &p.sessions_dir,
            p.registry.as_deref(),
            &mut self.desktop_cache.borrow_mut(),
            history.clone(),
        ) {
            Ok(d) => look.desktop = Some(d),
            Err(e) => look.unreadable = Some(format!("desktop: {}", e.0)),
        }
        match headless::HeadlessOwner::new(
            &p.headless_dir,
            &mut self.seen.borrow_mut(),
            alive,
            history,
        ) {
            Ok(h) => look.headless = Some(h),
            Err(e) => {
                look.unreadable.get_or_insert(format!("headless: {}", e.0));
            }
        }
        look
    }
}

impl OwnerLook<'_> {
    /// Why a reader could not read its records, when one could not.
    pub fn unreadable(&self) -> Option<&str> {
        self.unreadable.as_deref().or(self.set.named.unreadable())
    }

    /// The combined answer for one item: one `no` from any reader gives `Mine`; else a `yes` gives `Over`; a reader
    /// that cannot read, or readers that all say `not mine`, give `Unknown`.
    pub fn ask(&mut self, item: &Item, run: &Run) -> OwnerAnswer {
        if self.unreadable.is_some() {
            return OwnerAnswer::Unknown;
        }
        let mut over = None;
        let said = [
            ("desktop", self.desktop.as_mut().map(|d| d.ask(item))),
            ("headless", self.headless.as_mut().map(|h| h.ask(item))),
        ];
        for (name, answer) in said {
            match answer {
                Some(Answer::No(_)) => return mine(name),
                Some(Answer::Yes(_)) => {
                    over.get_or_insert(name.to_string());
                }
                _ => {}
            }
        }
        self.set.named.ask_after(item, run, over)
    }

    /// The combined owner of one process, its program path asked as the path.
    pub fn owner_of_process(&mut self, process: &Process) -> OwnerAnswer {
        let item = Item {
            path: process.command.clone(),
            pid: Some(process.pid),
            ..Item::default()
        };
        self.ask(&item, &start)
    }

    /// The combined owner of one folder.
    pub fn owner_of_folder(&mut self, folder: &Folder) -> OwnerAnswer {
        let item = Item {
            path: folder.path.clone(),
            ..Item::default()
        };
        self.ask(&item, &start)
    }
}

impl Drop for OwnerLook<'_> {
    fn drop(&mut self) {
        if let Some(h) = self.set.history.borrow().as_ref() {
            h.borrow_mut().end_look();
        }
    }
}
