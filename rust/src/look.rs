//! The loop's own look: the process, owner and git readings put together for the judge (`judge::Look`).
//! Pure: it starts no program and removes nothing. What it cannot read stays unread (`None`, `Unknown`), and the judge
//! keeps an item that depends on it, so a look with gaps costs time and never removes anything.
//!
//! `take_look_with` adds what the caller read (lsof texts, session records flag, protected list); `git_from_outputs`
//! maps git's text to an answer. The loop's own reads are the caller's, started where programs may start.
//!
//! Read here: the process list (given by the caller, who read it from the kernel), the owner of a process from that
//! list alone (`owners::process`), the git answer for a folder from the folders above it. Not read yet: the session
//! records (`owners_readable` stays false, so every folder is kept), the working folders and open files of processes,
//! the protected list, and git's own answer for a folder inside a repository (that needs git started).

use crate::judge::{judge_with, Look};
use crate::liveness::parse_lsof_cwds;
use crate::owners::process::ProcessOwner;
use crate::owners::{Answer, Item as OwnerItem};
use crate::types::{GitAnswer, Item, OwnerAnswer, ProcRef, Process, Verdict};
use std::path::Path;

/// A look at `now_ms` for the user `user_id`, from a process list the kernel gave. An empty list is no look
/// (`read` false), and the judge then keeps every item.
pub fn take_look(procs: &[Process], now_ms: i64, user_id: u32) -> Look {
    Look {
        read: !procs.is_empty(),
        now_ms,
        user_id,
        procs: (!procs.is_empty()).then(|| {
            procs
                .iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command.clone(),
                })
                .collect()
        }),
        ..Look::default()
    }
}

/// What the loop read besides the process list, each part `None` (or false) when it could not be read. The caller
/// reads them (lsof, the session records, the protected list); this file starts no program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Readings {
    pub boot_ms: i64,
    pub idle_days: i64,
    pub low_space: bool,
    pub owners_readable: bool,
    /// The text of `lsof -F n` for the working folders of processes.
    pub cwd_lsof: Option<String>,
    /// The text of `lsof -F n` for the files processes hold open.
    pub open_lsof: Option<String>,
    pub unreadable_may_be_in: bool,
    pub protected: Option<Vec<String>>,
    pub system_flagged: Vec<String>,
}

/// A look from the process list and the other readings. A part not read stays `None`, and the judge keeps what
/// depends on it. With no process list the look is not read at all.
pub fn take_look_with(procs: &[Process], now_ms: i64, user_id: u32, reads: &Readings) -> Look {
    let mut look = take_look(procs, now_ms, user_id);
    if !look.read {
        return look;
    }
    look.boot_ms = reads.boot_ms;
    look.idle_days = reads.idle_days;
    look.low_space = reads.low_space;
    look.owners_readable = reads.owners_readable;
    look.cwds = reads.cwd_lsof.as_deref().map(parse_lsof_cwds);
    look.open_paths = reads.open_lsof.as_deref().map(parse_lsof_cwds);
    look.unreadable_may_be_in = reads.unreadable_may_be_in;
    look.protected = reads.protected.clone();
    look.system_flagged = reads.system_flagged.clone();
    look
}

/// Git's answer for a folder from the text of `git status --porcelain` and of the commits no remote holds
/// (`git log --branches --not --remotes --oneline`). Either text missing means git could not be asked: `Unknown`.
pub fn git_from_outputs(status: Option<&str>, unpushed: Option<&str>) -> GitAnswer {
    match (status, unpushed) {
        (Some(s), _) if !s.trim().is_empty() => GitAnswer::Dirty,
        (Some(_), Some(u)) if !u.trim().is_empty() => GitAnswer::Unpushed,
        (Some(_), Some(_)) => GitAnswer::Clean,
        _ => GitAnswer::Unknown,
    }
}

/// The owner of `process` from the list `procs`: a live parent owns it, a gone parent means it is over.
pub fn owner_in(procs: &[Process], process: &Process) -> OwnerAnswer {
    let item = OwnerItem {
        pid: Some(process.pid),
        ..OwnerItem::default()
    };
    match ProcessOwner::new(procs).ask(&item) {
        Answer::Yes(why) => OwnerAnswer::Over {
            who: why.unwrap_or_default(),
        },
        Answer::No(why) => OwnerAnswer::Mine { who: why },
        Answer::NotMine => OwnerAnswer::NotMine,
    }
}

/// What can be said about git for a folder without starting git: `NotARepo` when no `.git` is in it or above it,
/// else `Unknown` (git itself must say whether the work is saved, and an unknown answer keeps the item).
pub fn git_of_dir(path: &str) -> GitAnswer {
    let mut dir = Some(Path::new(path));
    while let Some(d) = dir {
        if d.join(".git").symlink_metadata().is_ok() {
            return GitAnswer::Unknown;
        }
        dir = d.parent();
    }
    GitAnswer::NotARepo
}

/// The verdict for one process of `procs` under `look`.
pub fn verdict_of_process(procs: &[Process], process: &Process, look: &Look) -> Verdict {
    judge_with(
        &Item::Process(process.clone(), owner_in(procs, process)),
        look,
    )
}
