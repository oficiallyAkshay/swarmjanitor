//! Part 3 (judge): the rules and the folder questions. Port of `questions` and the `no-rule-folder` and
//! `no-rule-process` rules of `src/judge.mjs`: in use, unsaved work, changed lately, protected, safe to touch, idle and
//! system flags, asked in the Node order; the first keep wins, and a check that cannot run keeps the item.
//!
//! The judge only reads. Everything it cannot read for itself (the process list, the working folders of processes, the
//! open files, the session records, the git answer, the file flags) comes in through `Look` and `Item`, read by the other
//! parts; an unread part is `None` and keeps the item. It starts no program and never acts on a `Remove`.
//!
//! Not ported here: the registered rule files (`rules.json`), the rule kinds that carry their own checks, the full
//! walk of `inspect` (nested volumes, hard links) and `checkoutsSaved` (the git answer comes from `GitAnswer`).

use crate::liveness::{dir_has_live_cwd, within};
use crate::types::{Folder, GitAnswer, Item, Kind, OwnerAnswer, Process, Verdict};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// One day in milliseconds.
pub const DAY_MS: i64 = 24 * 60 * 60_000;
/// The idle days when the look names none (`DEFAULT_IDLE_DAYS`).
pub const DEFAULT_IDLE_DAYS: i64 = 7;
/// The idle days while space is low (`LOW_SPACE_IDLE_DAYS`).
pub const LOW_SPACE_IDLE_DAYS: i64 = 1;
/// The keep of a folder no owner is known for that changed lately (`BACKSTOP_KEEP`).
pub const BACKSTOP_KEEP: &str =
    "no owner is known, and it changed since the last restart and within the idle days";
/// The keep of a folder asked while the open files of the processes were not read (`in_use`).
pub const OPEN_FILES_UNREAD: &str = "open files could not be checked";
const SYSTEM_PROTECTS: &str = "the system protects it from removal";

/// What the judge is told about the machine in this look. `read` is false for a look nobody took: the judge then keeps.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Look {
    pub read: bool,
    pub now_ms: i64,
    /// When the Mac last started, in ms since the epoch.
    pub boot_ms: i64,
    pub idle_days: i64,
    pub low_space: bool,
    pub user_id: u32,
    /// The session records could be read.
    pub owners_readable: bool,
    /// Working folders of live processes; `None` when they could not be listed.
    pub cwds: Option<Vec<String>>,
    /// Paths open in live processes; `None` when they could not be listed.
    pub open_paths: Option<Vec<String>>,
    /// A process whose files could not be read may be inside any folder.
    pub unreadable_may_be_in: bool,
    pub procs: Option<Vec<crate::types::ProcRef>>,
    /// The protected list: absolute paths and command names; `None` when it could not be read.
    pub protected: Option<Vec<String>>,
    /// The protected list's entries (apps, open sessions, the engine), matched against the whole command line.
    /// `None`: not read, and the process is kept. The home folder is where an app of the user lives.
    pub protected_entries: Option<Vec<crate::protected::Entry>>,
    pub home: String,
    /// Folders no rule reaches, as (name, root).
    pub never_reached: Vec<(String, String)>,
    /// Paths found under a file flag that forbids removal (read just before, by the part that may run `find`).
    pub system_flagged: Vec<String>,
}

struct Out {
    verdict: Verdict,
    lifts_at: Option<i64>,
    /// The number of the question that kept the item (0 when none did, or the keep names none).
    question: u8,
}

impl Out {
    fn q(mut self, n: u8) -> Out {
        self.question = n;
        self
    }
}

fn keep(why: impl Into<String>) -> Out {
    Out {
        verdict: Verdict::Keep(why.into()),
        lifts_at: None,
        question: 0,
    }
}

fn keep_until(why: &str, changed_at: i64, look: &Look) -> Out {
    Out {
        verdict: Verdict::keep(why),
        lifts_at: Some(changed_at + idle_ms(look, false)),
        question: 7,
    }
}

/// What kind of item this is.
pub fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Process(..) => Kind::Process,
        Item::Folder(..) => Kind::Folder,
    }
}

/// The verdict for one item with no look taken: the judge keeps it, saying so.
pub fn judge(item: &Item) -> Verdict {
    judge_with(item, &Look::default())
}

/// The verdict for one item, with the look the other parts took.
pub fn judge_with(item: &Item, look: &Look) -> Verdict {
    run(item, look).verdict
}

/// The verdict and the number of the question that kept the item (0 when no question names it), which the loop reads to
/// know what can lift a keep (`verdict.question` in `src/judge.mjs`).
pub fn judge_asked(item: &Item, look: &Look) -> (Verdict, u8) {
    let out = run(item, look);
    (out.verdict, out.question)
}

/// When a keep given for a recent change can lift at the soonest (`liftsAt`), in ms; `None` for any other answer.
pub fn lifts_at(item: &Item, look: &Look) -> Option<i64> {
    run(item, look).lifts_at
}

fn run(item: &Item, look: &Look) -> Out {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    match item {
        Item::Folder(f, owner, git) => folder(f, owner, *git, look),
        Item::Process(p, owner) => process(p, owner, look),
    }
}

// ── time ────────────────────────────────────────────────────────────────────

fn idle_ms(look: &Look, low: bool) -> i64 {
    let days = if look.idle_days > 0 {
        look.idle_days
    } else {
        DEFAULT_IDLE_DAYS
    };
    (if low {
        days.min(LOW_SPACE_IDLE_DAYS)
    } else {
        days
    }) * DAY_MS
}

/// What an item nothing proves or attributes must have been unchanged since.
fn backstop(look: &Look) -> i64 {
    look.boot_ms
        .max(look.now_ms - idle_ms(look, look.low_space))
}

fn changed_ms(m: &fs::Metadata) -> i64 {
    let at = |s: i64, n: i64| s * 1000 + n / 1_000_000;
    at(m.mtime(), m.mtime_nsec()).max(at(m.ctime(), m.ctime_nsec()))
}

/// The time of the folder's own change when it is after `since` (`changedAtTop`); nothing inside is read.
fn changed_at_top(path: &str, since: i64) -> Option<i64> {
    let m = fs::symlink_metadata(path).ok()?;
    let at = changed_ms(&m);
    (m.is_dir() && at > since).then_some(at)
}

enum Change {
    Nothing,
    At(i64),
    Unreadable,
}

/// The first change after `since` in the folder or anything inside it (`changeAfter`). No link is followed.
fn change_after(path: &str, since: i64) -> Change {
    let mut stack = vec![PathBuf::from(path)];
    while let Some(cur) = stack.pop() {
        let Ok(m) = fs::symlink_metadata(&cur) else {
            return Change::Unreadable;
        };
        let at = changed_ms(&m);
        if at > since {
            return Change::At(at);
        }
        if m.is_dir() {
            let Ok(entries) = fs::read_dir(&cur) else {
                return Change::Unreadable;
            };
            for e in entries {
                match e {
                    Ok(e) => stack.push(e.path()),
                    Err(_) => return Change::Unreadable,
                }
            }
        }
    }
    Change::Nothing
}

// ── the questions ───────────────────────────────────────────────────────────

fn key(p: &str) -> String {
    let t = if p.len() > 1 {
        p.trim_end_matches('/')
    } else {
        p
    };
    t.to_lowercase()
}

fn in_or_equal(a: &str, b: &str) -> bool {
    a == b
        || a.starts_with(&if b == "/" {
            "/".to_string()
        } else {
            format!("{b}/")
        })
}

/// The name of the folder no rule reaches that `path` is in or holds (`neverReached`).
fn never_reached(path: &str, roots: &[(String, String)]) -> Option<String> {
    let mut paths = vec![key(path)];
    if let Ok(real) = fs::canonicalize(path) {
        let r = key(&real.to_string_lossy());
        if !paths.contains(&r) {
            paths.push(r);
        }
    }
    let trash = |p: &str| {
        ["/.trash/", "/.trashes/"].iter().any(|t| p.contains(t))
            || p.ends_with("/.trash")
            || p.ends_with("/.trashes")
    };
    if paths.iter().any(|p| trash(p)) {
        return Some("the Trash".to_string());
    }
    roots.iter().find_map(|(name, root)| {
        let r = key(root);
        paths
            .iter()
            .any(|p| in_or_equal(p, &r) || in_or_equal(&r, p))
            .then(|| name.clone())
    })
}

/// A name apps use for their own entries (`isAppName`).
fn is_app_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "homed"
        || n == "temporaryitems"
        || [
            ".", "com.", "org.", "net.", "io.", "notion.", "group.", "claude",
        ]
        .iter()
        .any(|s| n.starts_with(s))
}

/// The package managers' lockfiles: they only list versions, so they never count as a held lock.
const LOCKFILES: [&str; 6] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
];

fn lock_inside(path: &str) -> Result<Option<&'static str>, ()> {
    let entries = fs::read_dir(path).map_err(|_| ())?;
    for e in entries {
        let name = e.map_err(|_| ())?.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        let lock = lower.ends_with(".lock") || lower == "lock" || lower == "singletonlock";
        if lock && !LOCKFILES.contains(&name.as_str()) {
            return Ok(Some("a lock is held inside"));
        }
    }
    Ok(None)
}

/// What keeps a folder in use: a process inside, a file open inside, a process naming it (`inUse`).
fn in_use(path: &str, look: &Look) -> Option<&'static str> {
    if dir_has_live_cwd(look.cwds.as_deref(), path, look.unreadable_may_be_in) != Some(false) {
        return Some("a process is inside, or that could not be checked");
    }
    let Some(open) = look.open_paths.as_ref() else {
        return Some(OPEN_FILES_UNREAD);
    };
    let mut roots = vec![path.to_string()];
    match fs::canonicalize(path) {
        Ok(real) => {
            let r = real.to_string_lossy().to_string();
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
        Err(_) => return Some("the folder could not be resolved"),
    }
    if open.iter().any(|p| roots.iter().any(|r| within(p, r))) {
        return Some("a process has a file open inside");
    }
    let Some(procs) = look.procs.as_ref() else {
        return Some("processes could not be checked");
    };
    if procs
        .iter()
        .any(|p| roots.iter().any(|r| p.command.contains(r.as_str())))
    {
        return Some("a live process names it");
    }
    None
}

/// The unsaved work the git answer names (`workSaved`); a folder git knows nothing about holds none.
fn unsaved(git: GitAnswer) -> Option<&'static str> {
    match git {
        GitAnswer::Clean | GitAnswer::NotARepo => None,
        GitAnswer::Dirty => Some("a git checkout with local changes"),
        GitAnswer::Unpushed => Some(
            "a git checkout with commits no remote that still exists holds, or git could not say",
        ),
        GitAnswer::Unknown => Some("a git checkout that could not be checked"),
    }
}

/// True when `entry` of the protected list covers the item (`protects`).
fn protects(entry: &str, path: Option<&str>, command: &str) -> bool {
    if entry.is_empty() {
        return false;
    }
    match path {
        Some(p) => entry.starts_with('/') && (within(p, entry) || within(entry, p)),
        None => command.contains(entry),
    }
}

fn protected_hit<'a>(
    look: &'a Look,
    path: Option<&str>,
    command: &str,
) -> Result<Option<&'a String>, ()> {
    let list = look.protected.as_ref().ok_or(())?;
    Ok(list.iter().find(|e| protects(e, path, command)))
}

const COULD_NOT_FINISH: &str =
    "kept: the judge could not finish its check, so it left the item alone";

fn folder(f: &Folder, owner: &OwnerAnswer, git: GitAnswer, look: &Look) -> Out {
    let path = f.path.as_str();
    let backstop = backstop(look);
    // What no rule touches, asked first: it costs no probe.
    if let Some(name) = never_reached(path, &look.never_reached) {
        return keep(format!("no rule reaches {name}"));
    }
    // 1: its owner can be read.
    if !look.owners_readable {
        return keep("its owner cannot be read: session records unreadable").q(1);
    }
    // 2: the owner is alive, over or unknown.
    let state = match owner {
        OwnerAnswer::Mine { .. } => {
            return keep("its owner is alive: its session is not over").q(2)
        }
        OwnerAnswer::Over { .. } => "over",
        OwnerAnswer::NotMine | OwnerAnswer::Unknown => "unknown",
    };
    // An app's own name is an early check of the no-rule folder.
    let base = path.rsplit('/').next().unwrap_or(path);
    if is_app_name(base) {
        return keep("an app's own name");
    }
    // 7: changed lately, in one stat.
    if state == "unknown" {
        if let Some(at) = changed_at_top(path, backstop) {
            return keep_until(BACKSTOP_KEEP, at, look);
        }
    }
    // 3: in use.
    if let Some(why) = in_use(path, look) {
        return keep(why).q(3);
    }
    match lock_inside(path) {
        Ok(Some(why)) => return keep(why).q(3),
        Ok(None) => {}
        Err(()) => return keep(COULD_NOT_FINISH).q(3),
    }
    // 4: unsaved work.
    if let Some(why) = unsaved(git) {
        return keep(why).q(4);
    }
    // 5: protected.
    match protected_hit(look, Some(path), "") {
        Err(()) => return keep("the protected list cannot be read").q(5),
        Ok(Some(hit)) => return keep(format!("it is protected ({hit})")).q(5),
        Ok(None) => {}
    }
    // 6: safe to touch.
    let Ok(m) = fs::symlink_metadata(path) else {
        return keep(COULD_NOT_FINISH).q(6);
    };
    if m.file_type().is_symlink() || !m.is_dir() {
        return keep("not a plain directory").q(6);
    }
    if m.uid() != look.user_id {
        return keep("owned by another user").q(6);
    }
    // 7: idle.
    if state == "unknown" {
        match change_after(path, backstop) {
            Change::Nothing => {}
            Change::At(at) => return keep_until(BACKSTOP_KEEP, at, look),
            Change::Unreadable => return keep(BACKSTOP_KEEP).q(7),
        }
    }
    // 8: rebuildable: the no-rule folder is not. Then the system flags, last.
    if look.system_flagged.iter().any(|p| within(p, path)) {
        return keep(SYSTEM_PROTECTS).q(6);
    }
    let why = if state == "over" {
        "its owner is gone"
    } else {
        "no owner is known and it is idle past the backstop"
    };
    Out {
        verdict: Verdict::Remove(format!(
            "rule no-rule-folder: a folder no rule matches; {why}, nothing uses it, nothing in it is saved only here, it is not protected and it is safe to touch"
        )),
        lifts_at: None,
        question: 0,
    }
}

fn process(p: &Process, owner: &OwnerAnswer, look: &Look) -> Out {
    // What no rule touches: a process on the protected list.
    if let Ok(Some(hit)) = protected_hit(look, None, &p.command) {
        return keep(format!("on the protected list: {hit}")).q(5);
    }
    // The entries of the shipped list: an unread list keeps, like the strings above.
    let Some(entries) = look.protected_entries.as_ref() else {
        return keep("the protected list cannot be read");
    };
    let procs = look.procs.as_deref().unwrap_or(&[]);
    if let Some(name) =
        crate::protected::protected_by(p.pid, p.ppid, &p.command, procs, entries, &look.home)
    {
        return keep(format!("on the protected list: {name}"));
    }
    // 1: its owner can be read.
    if look.procs.is_none() {
        return keep("its owner cannot be read: the process list is unknown").q(1);
    }
    // 2: the owner is alive, over or unknown.
    let state = match owner {
        OwnerAnswer::NotMine => return keep("the process is no longer in the list").q(2),
        OwnerAnswer::Mine { .. } => "alive",
        OwnerAnswer::Over { .. } => "over",
        OwnerAnswer::Unknown => "unknown",
    };
    // 5: protected (a list that cannot be read keeps).
    if protected_hit(look, None, &p.command).is_err() {
        return keep("the protected list cannot be read").q(5);
    }
    // 6: safe to touch.
    if p.pid <= 1 {
        return keep("a system process").q(6);
    }
    if p.uid != look.user_id {
        return keep("a process of another user").q(6);
    }
    // 6: busy. A process with a live owner is never ended; the rule only names it.
    if state == "alive" {
        return keep("its owner is alive: its parent process runs").q(6);
    }
    let why = if state == "over" {
        "its owner is gone"
    } else {
        "no owner is known and it is idle past the backstop"
    };
    Out {
        verdict: Verdict::Remove(format!(
            "rule no-rule-process: a process no rule matches; {why}"
        )),
        lifts_at: None,
        question: 0,
    }
}

/// One step of the judge's question list. The first step that keeps the item wins; the list is in the order the
/// Node judge asks (`questions` in `src/judge.mjs`). `number` is the question's number, which the slow loop reads to
/// know what can lift a keep (2 is a session's end, 7 is the passing of time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub number: u8,
    pub name: &'static str,
    /// Only a folder is asked this step.
    pub folder_only: bool,
}

const fn step(number: u8, name: &'static str, folder_only: bool) -> Step {
    Step {
        number,
        name,
        folder_only,
    }
}

/// The questions in the order they are asked, as in the Node judge. A rule's own checks (early ones before
/// "changed lately", late ones after "safe to touch") are added by the rule; only the two no-rule rules are ported.
pub const QUESTIONS: [Step; 12] = [
    step(1, "owner readable", false),
    step(2, "owner alive", false),
    step(7, "changed lately", true),
    step(3, "in use", true),
    step(4, "unsaved work", true),
    step(5, "protected", false),
    step(6, "safe to touch", false),
    step(6, "busy", false),
    step(7, "idle", false),
    step(8, "rebuildable", false),
    step(6, "system flags", true),
    step(0, "remove", false),
];

/// What a rule says about its owner: a session, a parent process, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerKind {
    Session,
    Parent,
    NoOwner,
}

/// Question 1: can the owner be read at all? `readable` says whether the session records (or the process list) are known.
pub fn owner_readable(owner: OwnerKind, readable: bool) -> Option<&'static str> {
    match (owner, readable) {
        (OwnerKind::Session, false) => Some("its owner cannot be read: session records unreadable"),
        (OwnerKind::Parent, false) => Some("its owner cannot be read: the process list is unknown"),
        _ => None,
    }
}

/// True when `entry` of the protected list covers the item: a folder path holds it or sits in it, a process
/// command contains the name.
fn protects_item(entry: &str, item: &Item) -> bool {
    if entry.is_empty() {
        return false;
    }
    match item {
        Item::Folder(f, ..) => {
            let within =
                |a: &str, b: &str| a == b || a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
            entry.starts_with('/') && (within(&f.path, entry) || within(entry, &f.path))
        }
        Item::Process(p, _) => p.command.contains(entry),
    }
}

/// Question 5: a keep when the protected list names the item; `None` list means it cannot be read.
pub fn protected(item: &Item, list: Option<&[String]>) -> Option<String> {
    let list = match list {
        Some(l) => l,
        None => return Some("the protected list cannot be read".to_string()),
    };
    list.iter()
        .find(|e| protects_item(e, item))
        .map(|hit| format!("it is protected ({hit})"))
}

/// Question 6 for a process: a system process, an unreadable user, or another user's process is kept.
pub fn process_safe(pid: i32, uid: Option<u32>, my_uid: u32) -> Option<&'static str> {
    if pid <= 1 {
        return Some("a system process");
    }
    match uid {
        None => Some("its user cannot be read"),
        Some(u) if u != my_uid => Some("a process of another user"),
        Some(_) => None,
    }
}

/// Question 8: a thing that can be rebuilt is kept while there is no pressure and its owner is not known to be gone.
pub fn rebuildable_keep(
    owner_over: bool,
    rebuildable: bool,
    pressure: bool,
    subject: Kind,
) -> Option<String> {
    if owner_over || !rebuildable || pressure {
        return None;
    }
    let no_pressure = match subject {
        Kind::Folder => "space is not low",
        Kind::Process => "memory is not hot",
    };
    Some(format!("it can be rebuilt, and {no_pressure}"))
}
