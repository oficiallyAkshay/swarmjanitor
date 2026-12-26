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

/// What a records file looks like from outside: its size and change time, the change counter in its first 100 bytes,
/// and the size and change time of its write-ahead log (a file in that mode takes writes into the log and leaves the
/// counter alone until a checkpoint). Two equal stamps mean the file was not written between them. `None` when the
/// file cannot be read; the caller then reads the rows.
pub fn file_stamp(db: &str) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let stat = |p: &str| {
        std::fs::metadata(p)
            .map(|m| format!("{}:{}:{}", m.len(), m.mtime(), m.mtime_nsec()))
            .unwrap_or_default()
    };
    let mut head = [0u8; 100];
    std::fs::File::open(db).ok()?.read_exact(&mut head).ok()?;
    Some(format!(
        "{}|{:?}|{}",
        stat(db),
        &head[24..28],
        stat(&format!("{db}-wal"))
    ))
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

/// A set of names kept as 64-bit hashes, sorted: 8 bytes for each name and no text. A name that collides with another
/// is as unlikely as 1 in 10^11 for 20,000 names; the live set is checked first, so a collision keeps (fails closed).
#[derive(Default)]
struct Hashes(Vec<u64>);

fn hash(s: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in s.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
    }
    h
}

impl Hashes {
    fn has(&self, s: &str) -> bool {
        self.0.binary_search(&hash(s)).is_ok()
    }
    fn done(&mut self) {
        self.0.sort_unstable();
        self.0.dedup();
        self.0.shrink_to_fit();
    }
}

#[derive(Default)]
struct Work {
    roots: Vec<String>,
    closed: Hashes,
    open: Hashes,
}

#[derive(Default)]
struct Runs {
    roots: Vec<String>,
    live: Hashes,
    over: Hashes,
}

pub struct BoardOwner {
    works: Vec<Work>,
    runs: Vec<Runs>,
}

impl BoardOwner {
    pub fn new(boards: &[Board]) -> BoardOwner {
        let mut owner = BoardOwner {
            works: Vec::new(),
            runs: Vec::new(),
        };
        for b in boards {
            let mut part = owner.start(&b.worktrees, b.work.as_deref());
            for (id, state) in &b.runs {
                part.run(id, state);
            }
            for (id, stage) in &b.tickets {
                part.ticket(id, stage);
            }
            owner.finish(part);
        }
        owner
    }

    /// Reads each board's records file straight into the owner, one row at a time: only the runs' folder names and the
    /// tickets' ids are kept, as hashes, and no row is held. A file that cannot be read is an error; a missing
    /// `tickets` table means no ticket is closed.
    pub fn from_files(
        boards: &[(&str, &str, Option<&str>)],
    ) -> Result<BoardOwner, super::OwnerError> {
        let mut owner = BoardOwner {
            works: Vec::new(),
            runs: Vec::new(),
        };
        for (db, worktrees, work) in boards {
            if !std::path::Path::new(db).exists() {
                return Err(super::OwnerError::new("no board records file"));
            }
            let mut part = owner.start(worktrees, *work);
            crate::sys::sqlite::for_each_pair(
                db,
                "SELECT id, state FROM runs",
                &mut |id, state| part.run(id, state),
            )
            .map_err(super::OwnerError)?;
            let mut tickets = owner.start(worktrees, *work);
            let read = crate::sys::sqlite::for_each_pair(
                db,
                "SELECT id, stage FROM tickets",
                &mut |id, stage| tickets.ticket(id, stage),
            );
            if read.is_ok() {
                part.work = tickets.work;
            }
            owner.finish(part);
        }
        Ok(owner)
    }

    /// Bytes the kept names take, for the budget.
    pub fn kept_bytes(&self) -> usize {
        8 * (self
            .works
            .iter()
            .map(|w| w.closed.0.len() + w.open.0.len())
            .sum::<usize>()
            + self
                .runs
                .iter()
                .map(|r| r.live.0.len() + r.over.0.len())
                .sum::<usize>())
    }

    fn start(&self, worktrees: &str, work: Option<&str>) -> Part {
        Part {
            work: work.map(|_| Work::default()),
            work_root: work.map(path_keys),
            runs: Runs {
                roots: path_keys(worktrees),
                ..Runs::default()
            },
        }
    }

    fn finish(&mut self, mut part: Part) {
        part.runs.live.done();
        part.runs.over.done();
        self.runs.push(part.runs);
        if let Some(mut w) = part.work {
            w.roots = part.work_root.unwrap_or_default();
            w.closed.done();
            w.open.done();
            self.works.push(w);
        }
    }
}

#[derive(Default)]
struct Part {
    work: Option<Work>,
    work_root: Option<Vec<String>>,
    runs: Runs,
}

impl Part {
    fn run(&mut self, id: &str, state: &str) {
        let h = hash(&path_key(&run_folder(id)));
        if matches!(state, "done" | "failed" | "cancelled") {
            self.runs.over.0.push(h);
        } else {
            self.runs.live.0.push(h);
        }
    }

    fn ticket(&mut self, id: &str, stage: &str) {
        if let Some(w) = &mut self.work {
            if stage == "done" {
                w.closed.0.push(hash(&id.to_uppercase()));
            } else if !stage.is_empty() {
                w.open.0.push(hash(&id.to_uppercase()));
            }
        }
    }
}

impl BoardOwner {
    pub fn ask(&self, item: &Item) -> Answer {
        for key in path_keys(&item.path) {
            for work in &self.works {
                let Some(root) = work.roots.iter().find(|r| is_inside(&key, r)) else {
                    continue;
                };
                let name = key[root.len() + 1..].split('/').next().unwrap_or("");
                let id = ticket_of_folder(name);
                return match id {
                    // An id in both sets keeps (open is checked first).
                    Some(id) if work.open.has(&id) => {
                        Answer::No(format!("its ticket {id} is open"))
                    }
                    Some(id) if work.closed.has(&id) => Answer::yes(),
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
                for name in [first, second] {
                    if runs.live.has(name) {
                        return Answer::no("its board run is live");
                    }
                    if runs.over.has(name) {
                        return Answer::yes();
                    }
                }
            }
        }
        Answer::NotMine
    }
}
