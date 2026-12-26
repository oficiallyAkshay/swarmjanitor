//! Part 3 (judge): the one judge, ported from `src/judge.mjs`. It asks the questions of a rule in the order Node does and
//! the first keep wins. The safety rule comes first: a state that cannot be read (no process list, no session records,
//! git that failed, a user that cannot be read) is a keep, never a guess. The judge only answers; it removes nothing.
//!
//! Ported: the process rules that go by shape (`shapes::PORTED`), the protected list and the never-reached folders.
//! Not ported yet: the other process rules (they need the owner readers of OSS-5002) and the folder rules (they need
//! the folder facts of OSS-5004); each of them keeps its item, saying so. See `NOT_PORTED`.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::jsonv::{self, Value};
use crate::protected::{self, Entry};
use crate::shapes::PORTED;
use crate::types::{GitAnswer, OwnerAnswer, Process, Verdict};

const FACTS: &str = include_str!("../../src/facts.json");

/// The rule's own word on a verdict the folder questions gave a folder it found: a removal stands only when the
/// rule's own checks are ported. A rule that is not ported keeps the folder, saying so; a keep stays a keep.
pub fn gate_folder(rule_name: &str, verdict: Verdict) -> Verdict {
    if !matches!(verdict, Verdict::Remove(_)) {
        return verdict;
    }
    let ported = crate::foldrules::FOLDER_PORTED.contains(&rule_name);
    match rule(rule_name) {
        Some(r) if r.folder && !ported => Verdict::Keep(format!(
            "rule {rule_name} is not ported to Rust yet, so the folder stays"
        )),
        Some(r) if r.folder => verdict,
        _ => Verdict::keep("no rule judges this kind"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// What a rule says about its owner: a session, a parent process, or none.
pub enum OwnerKind {
    NoOwner,
    Parent,
    Session,
}

/// The facts of one rule, read from `src/facts.json`.
#[derive(Debug, Clone)]
pub struct Rule {
    pub name: String,
    pub about: String,
    pub folder: bool,
    pub owner: OwnerKind,
    pub act: String,
    pub rebuildable: bool,
    /// The rule's finds are a session's spare parts: in a memory spell it reaches under an open session.
    pub in_sessions: bool,
    pub grace_minutes: Option<f64>,
    pub idle_minutes: Option<f64>,
    pub quiet_minutes: Option<f64>,
}

/// Every rule of `src/facts.json`. A file that cannot be read gives no rule, and every item is then kept.
pub fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let Some(Value::Obj(map)) = jsonv::parse(FACTS)
            .as_ref()
            .and_then(|f| f.get("rules").cloned())
        else {
            return Vec::new();
        };
        map.iter()
            .map(|(name, v)| Rule {
                name: name.clone(),
                about: v
                    .get("about")
                    .and_then(Value::str)
                    .unwrap_or("")
                    .to_string(),
                folder: v.get("subject").and_then(Value::str) == Some("folder"),
                owner: match v.get("owner").and_then(Value::str) {
                    Some("none") => OwnerKind::NoOwner,
                    Some("parent") => OwnerKind::Parent,
                    _ => OwnerKind::Session,
                },
                act: v.get("act").and_then(Value::str).unwrap_or("").to_string(),
                rebuildable: v.get("rebuildable").and_then(Value::bool).unwrap_or(false),
                in_sessions: v.get("inSessions").and_then(Value::bool).unwrap_or(false),
                grace_minutes: v
                    .get("marks")
                    .and_then(|m| m.get("graceMinutes"))
                    .and_then(Value::num),
                idle_minutes: v
                    .get("marks")
                    .and_then(|m| m.get("idleMinutes"))
                    .and_then(Value::num),
                quiet_minutes: v
                    .get("marks")
                    .and_then(|m| m.get("quietMinutes"))
                    .and_then(Value::num),
            })
            .collect()
    })
}

pub fn rule(name: &str) -> Option<&'static Rule> {
    rules().iter().find(|r| r.name == name)
}

/// The rules whose judgement is not ported yet: their items are kept, and the reason says so.
pub fn not_ported() -> Vec<&'static str> {
    rules()
        .iter()
        .map(|r| r.name.as_str())
        .filter(|n| !PORTED.contains(n) && !crate::foldrules::FOLDER_PORTED.contains(n))
        .collect()
}

/// What the judge knows about the world. Every `Option` is a state that may be unreadable: `None` keeps the item.
#[derive(Debug, Clone, Default)]
pub struct Look {
    /// The process list; `None` when it could not be read.
    pub procs: Option<Vec<Process>>,
    /// The session records; `None` when they could not be read.
    pub sessions_readable: bool,
    /// The user the engine runs as; `None` when it cannot be read.
    pub user_id: Option<u32>,
    pub now_ms: i64,
    pub cpu_hot: bool,
    pub mem_long: bool,
    pub home: String,
    pub claude_config_dir: Option<String>,
    /// The user's protected apps (`protected` of rules.json).
    pub user_apps: Vec<String>,
    /// For each process: (listens on a TCP port, holds a live connection). A pid not here has unreadable ports.
    pub tcp: std::collections::HashMap<i32, (bool, bool)>,
    /// For each process: milliseconds its CPU time stayed below the activity mark. A pid not here counts as active.
    pub quiet_ms: std::collections::HashMap<i32, i64>,
    /// The headless agent jobs by process id (`owners::headless::jobs`); a pid not here is no headless job.
    pub headless: std::collections::HashMap<i32, HeadlessJob>,
    /// The boards the setting names, with their run records.
    pub boards: Vec<crate::owners::board::Board>,
    /// Rules the user switched off.
    pub off: HashSet<String>,
    /// The user's never-touch list holds patterns this part cannot match (no regex): such a list keeps the item.
    pub never_touch_set: bool,
    /// The session marks of each process (`dead-test-runs`); `None` when they could not be read.
    pub marks: Option<std::collections::HashMap<i32, crate::owners::SessionMarks>>,
    /// The pids of launchd's jobs; `None` when they could not be read.
    pub launchd_pids: Option<HashSet<i32>>,
    /// The bulk lists of the three bulk-work rules; `None` keeps every item of them.
    pub bulk_marks: Option<crate::bulk::Marks>,
    /// (memory hot, CPU hot); `None` when the heat could not be read.
    pub heat: Option<(bool, bool)>,
    /// The pids that listen on a port or a local socket; `None` when unread.
    pub listening: Option<HashSet<i32>>,
    /// The engine's own pids, which bulk work never touches.
    pub skip_pids: HashSet<i32>,
    pub self_pid: Option<i32>,
    /// The pids a person watches in a terminal.
    pub watched: HashSet<i32>,
    /// The working folder of a git command, by pid; a missing one counts as a real lock.
    pub cwds: std::collections::HashMap<i32, String>,
}

/// A headless agent job: its working folder, and how long its transcript has been quiet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessJob {
    pub cwd: Option<String>,
    pub quiet_ms: i64,
}

fn minutes(m: f64) -> String {
    if m.fract() == 0.0 {
        format!("{}", m as i64)
    } else {
        format!("{m}")
    }
}

enum Owner {
    Over,
    Alive(String),
    None,
}

/// What `rule_name` says of one process: the questions of `src/judge.mjs` in order, a keep at the first that fails.
pub fn judge_process(rule_name: &str, p: &Process, look: &Look) -> Verdict {
    let Some(rule) = rule(rule_name).filter(|r| !r.folder) else {
        return Verdict::keep("no rule judges this kind");
    };
    // Question 5, asked first: what no rule touches.
    let mut list: Vec<Entry> = protected::default_list().to_vec();
    list.extend(protected::user_entries(&look.user_apps));
    // A gentle act (lower, pause, resume) reads an entry as guarding the process it matches, never the tree under it:
    // those steps exist to slow the bulk work a session starts.
    if matches!(rule.act.as_str(), "lower" | "pause" | "resume") {
        for e in list.iter_mut() {
            e.tree = false;
        }
    }
    let procs = look.procs.as_deref().unwrap_or(&[]);
    // What an entry matches itself is never touched; what is only under one may be, in a memory spell.
    if let Some(own) = protected::protected_by(p, &[], &list, &look.home) {
        return Verdict::Keep(format!("on the protected list: {own}"));
    }
    let mut reach: Option<String> = None;
    if let Some(by) = protected::protected_by(p, procs, &list, &look.home) {
        if rule.in_sessions && look.mem_long {
            reach = Some(by);
        } else {
            return Verdict::Keep(format!("on the protected list: {by}"));
        }
    }
    if look.off.contains(rule_name) {
        return Verdict::keep("its rule is off");
    }
    if !PORTED.contains(&rule_name) {
        return Verdict::Keep(format!(
            "rule {rule_name} is not ported to Rust yet, so the item stays"
        ));
    }
    if matches!(
        rule_name,
        "lower-bulk-work" | "pause-bulk-work" | "resume-bulk-work"
    ) {
        let Some(marks) = look.bulk_marks.as_ref() else {
            return Verdict::keep("the bulk lists cannot be read");
        };
        if look.procs.is_none() {
            return Verdict::keep("its owner cannot be read: the process list is unknown");
        }
        if p.pid <= 1 {
            return Verdict::keep("a system process");
        }
        match look.user_id {
            None => return Verdict::keep("its user cannot be read"),
            Some(u) if u != p.uid => return Verdict::keep("a process of another user"),
            Some(_) => {}
        }
        if let Some(why) = crate::bulk::check(rule_name, p, marks, look) {
            return Verdict::Keep(why);
        }
        return Verdict::Remove(format!("rule {rule_name}: {}", rule.about));
    }
    // 1: owner readable.
    let Some(procs) = look.procs.as_deref() else {
        return Verdict::keep("its owner cannot be read: the process list is unknown");
    };
    // 2: owner alive.
    let owner = match rule.owner {
        OwnerKind::NoOwner => Owner::None,
        OwnerKind::Session if !look.sessions_readable => {
            return Verdict::keep("its owner cannot be read: session records unreadable")
        }
        OwnerKind::Session => {
            return Verdict::keep("its session records are not read by this part yet")
        }
        OwnerKind::Parent => match procs.iter().find(|q| q.pid == p.pid) {
            None => return Verdict::keep("the process is no longer in the list"),
            Some(q) if q.ppid <= 1 || !procs.iter().any(|x| x.pid == q.ppid) => Owner::Over,
            Some(_) => Owner::Alive("its parent process runs".to_string()),
        },
    };
    // 6: safe to touch.
    if p.pid <= 1 {
        return Verdict::keep("a system process");
    }
    match look.user_id {
        None => return Verdict::keep("its user cannot be read"),
        Some(u) if u != p.uid => return Verdict::keep("a process of another user"),
        Some(_) => {}
    }
    // The checks of one rule.
    if rule_name == "idle-tool-servers" {
        if !procs
            .iter()
            .any(|q| q.pid == p.pid && q.started_ms == p.started_ms)
        {
            return Verdict::keep("the process is gone");
        }
        if let Some(why) = crate::shapes::never_end_reason(&p.command, look.never_touch_set) {
            return Verdict::Keep(format!("never ended: {why}"));
        }
        let idle = rule.idle_minutes.unwrap_or(10.0);
        if look.now_ms - p.started_ms < (idle * 60_000.0) as i64 {
            return Verdict::Keep(format!("started less than {} minutes ago", minutes(idle)));
        }
    }
    if rule_name == "dead-test-runs" {
        let (Some(marks), Some(launchd)) = (look.marks.as_ref(), look.launchd_pids.as_ref()) else {
            return Verdict::keep("its session marks cannot be read");
        };
        let w = crate::deadruns::Proof {
            procs,
            marks,
            launchd,
            never_touch_set: look.never_touch_set,
        };
        if let Some(why) = crate::deadruns::proof(p, &w) {
            return Verdict::keep(why);
        }
    }
    if rule_name == "idle-dev-server" {
        match look.tcp.get(&p.pid) {
            None => return Verdict::keep("its ports could not be read"),
            Some((false, _)) => return Verdict::keep("it listens on no TCP port"),
            Some((true, true)) => return Verdict::keep("a client is connected now"),
            Some(_) => {}
        }
    }
    if rule_name == "gone-job-app" {
        if look.boards.is_empty() {
            return Verdict::keep("no board is set, so a live board run cannot be ruled out");
        }
        let from = crate::shapes::runs_from(&p.command).unwrap_or_default();
        let item = crate::owners::Item {
            path: from,
            ..Default::default()
        };
        match crate::owners::board::BoardOwner::new(&look.boards).ask(&item) {
            crate::owners::Answer::Yes(_) => {}
            crate::owners::Answer::No(why) => return Verdict::Keep(why),
            crate::owners::Answer::NotMine => {
                return Verdict::keep("no board run names its folder")
            }
        }
    }
    if rule_name == "quiet-headless-job" {
        if !look.sessions_readable {
            return Verdict::keep("its owner cannot be read: session records unreadable");
        }
        let Some(job) = look.headless.get(&p.pid) else {
            return Verdict::keep("it is not a headless agent job");
        };
        if look.boards.is_empty() {
            return Verdict::keep("no board is set, so a live board run cannot be ruled out");
        }
        let Some(cwd) = job.cwd.as_deref() else {
            return Verdict::keep("its working folder is unknown");
        };
        let item = crate::owners::Item {
            path: cwd.to_string(),
            ..Default::default()
        };
        if let crate::owners::Answer::No(_) =
            crate::owners::board::BoardOwner::new(&look.boards).ask(&item)
        {
            return Verdict::keep("its board run is live");
        }
    }
    // 6: busy. A live owner keeps the process; a hot Mac pauses it, never ends it.
    if let Owner::Alive(why) = &owner {
        let hot = if look.cpu_hot {
            Some("CPU is hot")
        } else if look.mem_long {
            Some("memory has stayed hot")
        } else {
            None
        };
        return match hot {
            Some(h) if rule.act != "name" => Verdict::Pause(format!(
                "its owner is alive ({why}) and {h}: paused, never ended"
            )),
            _ => Verdict::Keep(format!("its owner is alive: {why}")),
        };
    }
    // 7: idle.
    if let Some(g) = rule.grace_minutes {
        if look.now_ms - p.started_ms < (g * 60_000.0) as i64 {
            return Verdict::Keep(format!("started less than {} minutes ago", minutes(g)));
        }
    }
    if rule_name == "idle-simulator" {
        let idle = rule.idle_minutes.unwrap_or(30.0);
        let quiet = look.quiet_ms.get(&p.pid).copied().unwrap_or(0);
        if crate::shapes::simulator_used(procs, p) || quiet < (idle * 60_000.0) as i64 {
            return Verdict::Keep(format!(
                "a session used it within {} minutes",
                minutes(idle)
            ));
        }
    }
    if rule_name == "quiet-headless-job" {
        let quiet = rule.quiet_minutes.unwrap_or(30.0);
        let ms = look.headless.get(&p.pid).map_or(0, |j| j.quiet_ms);
        if ms < (quiet * 60_000.0) as i64 {
            return Verdict::Keep(format!("it wrote output within {} minutes", minutes(quiet)));
        }
    }
    if rule_name == "idle-dev-server" {
        let idle = rule.idle_minutes.unwrap_or(60.0);
        if look.quiet_ms.get(&p.pid).copied().unwrap_or(0) < (idle * 60_000.0) as i64 {
            return Verdict::Keep(format!(
                "it served a request within {} minutes",
                minutes(idle)
            ));
        }
    }
    if let Some(by) = reach {
        return Verdict::Remove(format!(
            "rule {rule_name}: {}; under {by}, it can be rebuilt and memory is hot",
            rule.about
        ));
    }
    let why = match owner {
        Owner::Over => "its owner is gone",
        _ => "it is idle past its mark",
    };
    Verdict::Remove(format!("rule {rule_name}: {}; {why}", rule.about))
}

/// What a folder rule says: nothing here can remove a folder yet. An owner or a git answer that is unknown is a keep
/// with its own reason; so is every other state, since the folder facts are not an input of this part yet.
pub fn judge_folder(
    rule_name: &str,
    owner: &OwnerAnswer,
    git: GitAnswer,
    look: &Look,
    path: &str,
) -> Verdict {
    if let Some(never) =
        protected::never_reached(path, &look.home, look.claude_config_dir.as_deref())
    {
        return Verdict::Keep(format!("no rule reaches {never}"));
    }
    if rule(rule_name).is_none_or(|r| !r.folder) {
        return Verdict::keep("no rule judges this kind");
    }
    if look.off.contains(rule_name) {
        return Verdict::keep("its rule is off");
    }
    match owner {
        OwnerAnswer::Unknown => {
            return Verdict::keep("its owner cannot be read: session records unreadable")
        }
        OwnerAnswer::Mine { who } => return Verdict::Keep(format!("its owner is alive: {who}")),
        OwnerAnswer::NotMine | OwnerAnswer::Over { .. } => {}
    }
    match git {
        GitAnswer::Unknown => Verdict::keep("a git checkout that could not be checked"),
        GitAnswer::Dirty => Verdict::keep("uncommitted or untracked files"),
        GitAnswer::Unpushed => Verdict::keep("commits no remote holds"),
        GitAnswer::Clean | GitAnswer::NotARepo => Verdict::Keep(format!(
            "rule {rule_name} is not ported to Rust yet, so the folder stays"
        )),
    }
}
