//! Part 2 (owners): who owns each process and folder. A port of `src/owners/` of the Node engine, which stays the
//! reference: every reader answers `Yes` (its session is over), `No` with why (it is live or paused) or `NotMine`, and
//! the shared cases (`test/cases/owners.json`) say the same for both engines. A reader that cannot read its records
//! gives an `OwnerError`, and the judge then keeps the item.
//!
//! The readers only read. Starting an owner command and reading a board's SQLite file are left to the caller, who
//! hands the answer in (`command`, `board`); the preview never starts a program (`tests/no_harm.rs`).

use crate::types::{Folder, GitAnswer, OwnerAnswer, Process};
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
    fn a_parent_loop_ends() {
        let procs = [p(5, 6), p(6, 5)];
        assert_eq!(chosen_pids(&procs, &[5]), vec![5, 6]);
    }
}
