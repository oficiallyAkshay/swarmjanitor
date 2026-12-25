//! Part 3 (judge): the rules. No body yet: every item is kept, whatever the other parts found.

use crate::types::{Item, Kind, Verdict};

/// What kind of item this is.
pub fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Process(..) => Kind::Process,
        Item::Folder(..) => Kind::Folder,
    }
}

/// The verdict for one item. A part without a body always answers keep.
pub fn judge(_item: &Item) -> Verdict {
    Verdict::keep("the Rust judge has no rules yet, so it leaves the item alone")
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
