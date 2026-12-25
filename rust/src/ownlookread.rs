//! What one walk reads for its own look: the folder rule registry (from `src/facts.json`, the file both engines read,
//! with the user's `rules.json` on top), the owner list (the desktop app's records and the headless session files) and
//! whether space is low. Everything here reads and never starts a program. A list that cannot be read is `None`, which
//! keeps every item that needs it and asks it again on the next walk.

use crate::json::{parse, Json};
use crate::ownlook::{Registry, RuleEntry};
use crate::types::ProcRef;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The shipped facts of every rule, the file the Node engine reads too.
const FACTS: &str = include_str!("../../src/facts.json");

/// The free-space mark of Node's `marks.diskLowPct`: space is low under this percent.
pub const DISK_LOW_PCT: f64 = 20.0;

fn same_kind(a: &Json, b: &Json) -> bool {
    matches!(
        (a, b),
        (Json::Num(_), Json::Num(_))
            | (Json::Bool(_), Json::Bool(_))
            | (Json::Str(_), Json::Str(_))
    )
}

/// The folder rules in the order Node loads them (by file name, which is the rule's name), each with its switch and
/// marks: the shipped ones, then what `user` (the text of `rules.json`) sets. A part of the user's file that fits no
/// rule, mark or type is left out, as Node's `applySettings` does; a file that is no object counts as none.
pub fn registry_from(facts: &str, user: Option<&str>) -> Registry {
    let facts = parse(facts);
    let user = user.and_then(parse).filter(Json::is_object);
    let Some(Json::Obj(rules)) = facts.as_ref().and_then(|f| f.get("rules")) else {
        return Registry::default();
    };
    let mut names: Vec<&(String, Json)> = rules
        .iter()
        .filter(|(_, r)| r.get("subject").and_then(Json::as_str) == Some("folder"))
        .collect();
    names.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    let mut out = Vec::new();
    for (name, rule) in names {
        let mut on = rule.get("on").and_then(Json::as_bool).unwrap_or(true);
        let mut marks: Vec<(String, Json)> = match rule.get("marks") {
            Some(Json::Obj(m)) => m.clone(),
            _ => Vec::new(),
        };
        if let Some(set) = user
            .as_ref()
            .and_then(|u| u.get(name))
            .filter(|s| s.is_object())
        {
            if let Some(b) = set.get("on").and_then(Json::as_bool) {
                on = b;
            }
            if let Some(Json::Obj(given)) = set.get("marks") {
                for (k, v) in given {
                    if let Some(slot) = marks
                        .iter_mut()
                        .find(|(mk, mv)| mk == k && same_kind(mv, v))
                    {
                        slot.1 = v.clone();
                    }
                }
            }
        }
        let text = |key: &str| rule.get(key).and_then(Json::as_str).map(str::to_string);
        out.push(RuleEntry {
            name: name.clone(),
            on,
            owner: text("owner"),
            judge: text("judge"),
            marks: Some(Json::Obj(marks)),
        });
    }
    Registry { rules: out }
}

/// The registry this build ships, with the user's `rules.json` text on top.
pub fn registry(user: Option<&str>) -> Registry {
    registry_from(FACTS, user)
}

/// True when free space, in percent of the volume, is under the mark. Unknown space is not low.
pub fn is_low(free_pct: Option<f64>) -> bool {
    free_pct.is_some_and(|p| p < DISK_LOW_PCT)
}

/// Where the owner readers look.
pub struct OwnerPaths {
    pub sessions_dir: String,
    pub registry_path: String,
    pub headless_dir: String,
    pub history_dir: String,
    /// The settings file of the engine (`settings.json`), whose `boards` and `ownerCommands` name more readers.
    pub settings_file: String,
}

impl OwnerPaths {
    pub fn under(home: &str, settings_dir: &str) -> OwnerPaths {
        let app = format!("{home}/Library/Application Support/Claude");
        OwnerPaths {
            sessions_dir: format!("{app}/claude-code-sessions"),
            registry_path: format!("{app}/git-worktrees.json"),
            headless_dir: format!("{home}/.claude/sessions"),
            history_dir: format!("{home}/.claude/projects"),
            settings_file: format!("{settings_dir}/settings.json"),
        }
    }
}

/// The owner readers `settings.json` names, past the desktop and headless ones: each board's records file is read now
/// (a file or `runs` table that cannot be read leaves the whole list unread, as Node's `loadOwners` returns null), and
/// each owner command is only named: it is started for an item, never for the list. A settings file that is missing or
/// cannot be parsed names none.
fn setting_readers(text: &str) -> Option<Vec<String>> {
    let Some(j) = parse(text) else {
        return Some(Vec::new());
    };
    let mut names = Vec::new();
    match j.get("boards") {
        Some(Json::Arr(list)) => {
            for b in list {
                let path = |k: &str| {
                    b.get(k)
                        .and_then(Json::as_str)
                        .filter(|p| p.starts_with('/'))
                };
                let (Some(db), Some(trees)) = (path("db"), path("worktrees")) else {
                    continue; // Node's settings reader drops a board that is not two absolute paths
                };
                crate::owners::board::Board::from_file(db, trees, path("work")).ok()?;
                names.push(format!("board {}", names.len() + 1));
            }
        }
        Some(Json::Null) | None => {}
        Some(_) => {}
    }
    if let Some(Json::Arr(list)) = j.get("ownerCommands") {
        for c in list {
            let ok = matches!(c, Json::Arr(a) if !a.is_empty()
                && a.iter().all(|x| x.as_str().is_some())
                && a[0].as_str().is_some_and(|p| p.starts_with('/')));
            if ok {
                names.push(format!("command {}", names.len() + 1));
            }
        }
    }
    Some(names)
}

/// The names of the owner readers that could be read, or `None` when one cannot (as Node's `loadOwners` returns null).
/// `procs` is the process list: a session of the headless files is alive when its process is in it.
pub fn read_owners(paths: &OwnerPaths, procs: Option<&[ProcRef]>) -> Option<Vec<String>> {
    use crate::owners::{desktop, headless, transcripts};
    let more = match std::fs::read_to_string(&paths.settings_file) {
        Ok(text) => setting_readers(&text)?,
        Err(_) => Vec::new(),
    };
    let procs = procs?;
    let live: HashSet<i32> = procs.iter().map(|p| p.pid).collect();
    let tr = Rc::new(RefCell::new(transcripts::Transcripts::new(
        &paths.history_dir,
        None,
    )));
    let registry = std::path::Path::new(&paths.registry_path)
        .exists()
        .then_some(paths.registry_path.as_str());
    let mut cache = desktop::DesktopCache::default();
    desktop::DesktopOwner::new(&paths.sessions_dir, registry, &mut cache, tr.clone()).ok()?;
    let mut seen = HashMap::new();
    headless::HeadlessOwner::new(
        &paths.headless_dir,
        &mut seen,
        &|pid| live.contains(&pid),
        tr,
    )
    .ok()?;
    let mut names = vec!["desktop".to_string(), "headless".to_string()];
    names.extend(more);
    Some(names)
}
