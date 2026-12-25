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
use crate::types::{GitAnswer, Item, Kind, OwnerAnswer, Process, Verdict};

const FACTS: &str = include_str!("../../src/facts.json");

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
        .filter(|n| !PORTED.contains(n))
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
    let procs = look.procs.as_deref().unwrap_or(&[]);
    if let Some(by) = protected::protected_by(p, procs, &list, &look.home) {
        return Verdict::Keep(format!("on the protected list: {by}"));
    }
    if look.off.contains(rule_name) {
        return Verdict::keep("its rule is off");
    }
    if !PORTED.contains(&rule_name) {
        return Verdict::Keep(format!(
            "rule {rule_name} is not ported to Rust yet, so the item stays"
        ));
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
        OwnerAnswer::NotMine => {}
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

/// What kind of item this is.
pub fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Process(..) => Kind::Process,
        Item::Folder(..) => Kind::Folder,
    }
}

/// The verdict for one item with nothing known of the world: every state is unreadable, so the item is kept.
pub fn judge(item: &Item) -> Verdict {
    judge_with(item, "", &Look::default())
}

/// The verdict for one item under `rule_name`. An item no rule is named for is kept, as Node's `no-rule-*` kinds do.
pub fn judge_with(item: &Item, rule_name: &str, look: &Look) -> Verdict {
    match item {
        Item::Process(p, _) => judge_process(
            if rule_name.is_empty() {
                "no-rule-process"
            } else {
                rule_name
            },
            p,
            look,
        ),
        Item::Folder(f, owner, git) => judge_folder(rule_name, owner, *git, look, &f.path),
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
/// "changed lately", late ones after "safe to touch") are added by the rule, which is not ported yet.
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
fn protects(entry: &str, item: &Item) -> bool {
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
        .find(|e| protects(e, item))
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
