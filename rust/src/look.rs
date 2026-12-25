//! The loop's own look: the process, owner and git readings put together for the judge (`judge::Look`).
//! Pure: it starts no program and removes nothing. What it cannot read stays unread (`None`, `Unknown`), and the judge
//! keeps an item that depends on it, so a look with gaps costs time and never removes anything.
//!
//! Read here: the process list (given by the caller, who read it from the kernel), the owner of a process from that
//! list alone (`owners::process`), the git answer for a folder from the folders above it. Not read yet: the session
//! records (`owners_readable` stays false, so every folder is kept), the working folders and open files of processes,
//! the protected list, and git's own answer for a folder inside a repository (that needs git started).

use crate::judge::{judge_with, Look};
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
    judge_with(&Item::Process(process.clone(), owner_in(procs, process)), look)
}
