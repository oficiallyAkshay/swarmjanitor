//! The reader for a board's runs. Port of `src/owners/board.mjs`. A run's worktree is `<worktrees>[/<repo>]/<run id>`,
//! the id with every character outside letters, digits, `.`, `_` and `-` turned into `-`. A board may also name `work`,
//! a folder of one folder per ticket, named by the ticket's id.
//!
//!   no        a run whose state is not over owns it (a waiting run is paused, not over); an open ticket's folder
//!   yes       the run is done, failed or cancelled; a closed ticket's folder
//!   not mine  outside every board's folders, or no run has that name
//!
//! `Board::from_file` reads the board's SQLite file read only through the system library (`sys::sqlite`); a caller may
//! also hand in the `runs` and `tickets` rows itself.

use super::{is_inside, path_key, path_keys, Answer, Item};
use std::collections::HashMap;

/// One board as the setting names it, with the rows of its records file.
#[derive(Debug, Clone, Default)]
pub struct Board {
    pub worktrees: String,
    pub work: Option<String>,
    /// `runs`: run id to state.
    pub runs: Vec<(String, String)>,
    /// `tickets`: ticket id to stage.
    pub tickets: Vec<(String, String)>,
}

impl Board {
    /// Reads the records file `db`. A file or `runs` table that cannot be read is an error, which keeps every item; a
    /// board with no `tickets` table has no closed ticket.
    pub fn from_file(
        db: &str,
        worktrees: &str,
        work: Option<&str>,
    ) -> Result<Board, super::OwnerError> {
        if !std::path::Path::new(db).exists() {
            return Err(super::OwnerError::new("no board records file"));
        }
        let runs = crate::sys::sqlite::read_pairs(db, "SELECT id, state FROM runs")
            .map_err(super::OwnerError)?;
        let tickets =
            crate::sys::sqlite::read_pairs(db, "SELECT id, stage FROM tickets").unwrap_or_default();
        Ok(Board {
            worktrees: worktrees.to_string(),
            work: work.map(str::to_string),
            runs,
            tickets,
        })
    }
}

/// The folder name a board gives the worktree of run `id`.
pub fn run_folder(id: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in id.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('-');
            in_run = true;
        }
    }
    out
}

/// The ticket id a work folder's name starts with, spelled as the board does ("oss4507-job" is "OSS-4507"), or `None`.
pub fn ticket_of_folder(name: &str) -> Option<String> {
    let b = name.as_bytes();
    let letters = b
        .iter()
        .take_while(|c| c.is_ascii_alphabetic())
        .count()
        .min(5);
    if letters < 2 {
        return None;
    }
    let mut at = letters;
    if b.get(at) == Some(&b'-') {
        at += 1;
    }
    let digits = b[at.min(b.len())..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let end = at + digits;
    if b.get(end).is_some_and(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!("{}-{}", &name[..letters], &name[at..end]).to_uppercase())
}

struct Work {
    roots: Vec<String>,
    /// Ticket id (upper case) to whether its stage is `done`; a ticket with no stage is left out.
    tickets: HashMap<String, bool>,
}

/// A board as the setting names it: its records file, its worktrees folder and its work folder.
pub struct BoardSpec<'a> {
    pub db: &'a str,
    pub worktrees: &'a str,
    pub work: Option<&'a str>,
}

fn run_is_over(state: &str) -> bool {
    matches!(state, "done" | "failed" | "cancelled")
}

struct Runs {
    roots: Vec<String>,
    over: HashMap<String, bool>,
}

pub struct BoardOwner {
    works: Vec<Work>,
    runs: Vec<Runs>,
}

impl BoardOwner {
    pub fn new(boards: &[Board]) -> BoardOwner {
        let works = boards
            .iter()
            .filter_map(|b| {
                b.work.as_ref().map(|w| Work {
                    roots: path_keys(w),
                    tickets: b
                        .tickets
                        .iter()
                        .filter(|(_, s)| !s.is_empty())
                        .map(|(id, s)| (id.to_uppercase(), s == "done"))
                        .collect(),
                })
            })
            .collect();
        let runs = boards
            .iter()
            .map(|b| Runs {
                roots: path_keys(&b.worktrees),
                over: b
                    .runs
                    .iter()
                    .map(|(id, state)| (path_key(&run_folder(id)), run_is_over(state)))
                    .collect(),
            })
            .collect();
        BoardOwner { works, runs }
    }

    /// Reads each board's records file and keeps only what `ask` needs: a run's folder with whether it is over, and a
    /// ticket with whether it is done. No row of text is kept, so the memory follows the answers, not the file. A file
    /// that cannot be read is an error, as in `Board::from_file`.
    pub fn from_files(specs: &[BoardSpec]) -> Result<BoardOwner, super::OwnerError> {
        let mut works = Vec::new();
        let mut runs = Vec::new();
        for b in specs {
            if !std::path::Path::new(b.db).exists() {
                return Err(super::OwnerError::new("no board records file"));
            }
            let mut over = HashMap::new();
            let mut tickets = HashMap::new();
            // The runs first; the tickets query may fail (no table): then no ticket is closed.
            crate::sys::sqlite::for_each_pair(
                b.db,
                &["SELECT id, state FROM runs"],
                |id, state| {
                    over.insert(path_key(&run_folder(id)), run_is_over(state));
                },
            )
            .map_err(super::OwnerError)?;
            let _ = crate::sys::sqlite::for_each_pair(
                b.db,
                &["SELECT id, stage FROM tickets"],
                |id, stage| {
                    if !stage.is_empty() {
                        tickets.insert(id.to_uppercase(), stage == "done");
                    }
                },
            );
            if let Some(w) = b.work {
                works.push(Work {
                    roots: path_keys(w),
                    tickets,
                });
            }
            runs.push(Runs {
                roots: path_keys(b.worktrees),
                over,
            });
        }
        Ok(BoardOwner { works, runs })
    }

    pub fn ask(&self, item: &Item) -> Answer {
        for key in path_keys(&item.path) {
            for work in &self.works {
                let Some(root) = work.roots.iter().find(|r| is_inside(&key, r)) else {
                    continue;
                };
                let name = key[root.len() + 1..].split('/').next().unwrap_or("");
                let id = ticket_of_folder(name);
                let stage = id.as_ref().and_then(|id| work.tickets.get(id)).copied();
                return match (stage, id) {
                    (Some(true), _) => Answer::yes(),
                    (Some(_), Some(id)) => Answer::No(format!("its ticket {id} is open")),
                    _ => Answer::No(format!("no known ticket for the folder {name}")),
                };
            }
            for runs in &self.runs {
                let Some(root) = runs.roots.iter().find(|r| is_inside(&key, r)) else {
                    continue;
                };
                // The run's folder is the first or, under a repository folder, the second name below the root.
                let mut names = key[root.len() + 1..].split('/');
                let first = names.next().unwrap_or("");
                let second = names.next().unwrap_or("");
                match runs.over.get(first).or_else(|| runs.over.get(second)) {
                    Some(false) => return Answer::no("its board run is live"),
                    Some(true) => return Answer::yes(),
                    None => {}
                }
            }
        }
        Answer::NotMine
    }
}
