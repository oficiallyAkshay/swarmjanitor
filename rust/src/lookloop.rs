//! The loop's look: what the judge is told about the machine, read only as far as a question needs it.
//!
//! A process question needs the process list and the protected list, and nothing else. A folder question also needs the
//! working folder and the open files of every live process (`inUse`), and that read is the costly one (one call for
//! each open file: 4,700 calls, 28 to 35 ms on a Mac with 770 processes). So the files are read on demand, once for each
//! process, and kept under the process's pid and start time: a later question reads only the processes that are new or
//! whose reading is older than `FILES_TTL_MS`. A process that is gone is dropped. A turn that asks no folder question
//! reads no file at all.

use crate::judge::{judge_with, Look};
use crate::types::{Item, OwnerAnswer, ProcRef, Process};
use std::collections::HashMap;
use std::path::PathBuf;

/// How long a reading of a process's files is used again. A file a process opens later is seen after this long at most.
pub const FILES_TTL_MS: i64 = 60_000;

/// What one process holds: `None` is a part that could not be read (another owner's process, or one that is gone).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcFiles {
    pub cwd: Option<String>,
    pub open: Option<Vec<String>>,
}

/// What a process question found over the candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Judged {
    pub asked: usize,
    pub kept: usize,
}

pub struct LookSource {
    facts: Option<PathBuf>,
    uid: u32,
    home: Option<String>,
    seen: HashMap<(i32, i64), (i64, ProcFiles)>,
    /// Processes whose files were read, in all.
    pub files_read: u64,
}

/// The `name` of each entry of the `protected` list of `facts.json`; `None` when it cannot be read.
pub fn read_protected(text: &str) -> Option<Vec<String>> {
    let j = crate::json::parse(text)?;
    let crate::json::Json::Arr(list) = j.get("protected")? else {
        return None;
    };
    Some(
        list.iter()
            .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from))
            .collect(),
    )
}

fn refs(all: &[Process]) -> Vec<ProcRef> {
    all.iter()
        .map(|p| ProcRef {
            pid: p.pid,
            ppid: p.ppid,
            uid: p.uid,
            command: p.command.clone(),
            started_ms: p.started_ms,
        })
        .collect()
}

/// As `refs`, but takes the list: each program path moves into its entry, so the look holds one copy of the paths and
/// not two (the peak of a turn with 650 processes).
fn refs_owned(all: Vec<Process>) -> Vec<ProcRef> {
    all.into_iter()
        .map(|p| ProcRef {
            pid: p.pid,
            ppid: p.ppid,
            uid: p.uid,
            command: p.command,
            started_ms: p.started_ms,
        })
        .collect()
}

impl LookSource {
    /// `facts` is the `facts.json` that holds the protected list; with none, the list is unread and the judge keeps.
    pub fn new(facts: Option<PathBuf>, uid: u32) -> Self {
        LookSource {
            facts,
            uid,
            home: None,
            seen: HashMap::new(),
            files_read: 0,
        }
    }

    /// The user's home folder, which the protected entries of an Applications folder need. With none, the protected
    /// list stays unread and the judge keeps.
    pub fn with_home(mut self, home: Option<String>) -> Self {
        self.home = home.filter(|h| !h.is_empty());
        self
    }

    /// The protected list: the command line of every process a shipped entry of `facts.json` covers (`protect`),
    /// read from the process list the question already holds. `None` when `facts.json` or the home folder is not known.
    fn protected(&self, procs: &[ProcRef]) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(self.facts.as_ref()?).ok()?;
        read_protected(&text)?;
        Some(crate::protect::protected_commands(
            procs,
            self.home.as_deref()?,
        ))
    }

    /// The look for a process question: the process list and the protected list. No file is read.
    pub fn process_look(&self, all: &[Process]) -> Look {
        let procs = refs(all);
        Look {
            read: true,
            user_id: self.uid,
            protected: self.protected(&procs),
            home: self.home.clone(),
            procs: Some(procs),
            ..Look::default()
        }
    }

    /// Asks the judge about each candidate process. The candidates are part of `all`, which the look takes over.
    pub fn judge_processes(&self, candidates: &[Process], all: Vec<Process>) -> Judged {
        let procs = refs_owned(all);
        let look = Look {
            read: true,
            user_id: self.uid,
            protected: self.protected(&procs),
            home: self.home.clone(),
            procs: Some(procs),
            ..Look::default()
        };
        let mut out = Judged::default();
        for p in candidates {
            out.asked += 1;
            if judge_with(&Item::Process(p.clone(), OwnerAnswer::Unknown), &look).is_keep() {
                out.kept += 1;
            }
        }
        out
    }

    /// The look for a folder question: the process look, and the working folders and open files of every process.
    /// `read` reads one process; it is called only for a process that is new or older than `FILES_TTL_MS`.
    pub fn folder_look(
        &mut self,
        all: &[Process],
        now_ms: i64,
        read: &mut dyn FnMut(i32) -> ProcFiles,
    ) -> Look {
        let live: std::collections::HashSet<(i32, i64)> =
            all.iter().map(|p| (p.pid, p.started_ms)).collect();
        self.seen.retain(|k, _| live.contains(k));
        for p in all {
            let key = (p.pid, p.started_ms);
            let fresh = self
                .seen
                .get(&key)
                .is_some_and(|(at, _)| now_ms - at < FILES_TTL_MS);
            if !fresh {
                self.files_read += 1;
                self.seen.insert(key, (now_ms, read(p.pid)));
            }
        }
        let (mut cwds, mut open, mut unreadable) = (Vec::new(), Vec::new(), false);
        for (_, f) in self.seen.values() {
            match &f.cwd {
                Some(c) => cwds.push(c.clone()),
                None => unreadable = true,
            }
            match &f.open {
                Some(o) => open.extend(o.iter().cloned()),
                None => unreadable = true,
            }
        }
        Look {
            now_ms,
            cwds: Some(cwds),
            open_paths: Some(open),
            unreadable_may_be_in: unreadable,
            ..self.process_look(all)
        }
    }
}

/// The files of one process on this system; a part that cannot be read is `None`. Off the Mac nothing is readable.
pub fn read_proc_files(pid: i32) -> ProcFiles {
    #[cfg(target_os = "macos")]
    {
        ProcFiles {
            cwd: crate::sys::procfiles::cwd(pid),
            open: crate::sys::procfiles::open_paths(pid),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        ProcFiles::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, started: i64) -> Process {
        Process {
            pid,
            ppid: 1,
            uid: 501,
            started_ms: started,
            command: format!("cmd{pid}"),
            ..Process::default()
        }
    }

    #[test]
    fn the_protected_list_gives_the_name_of_each_entry() {
        let t =
            r#"{"rules":[],"protected":[{"name":"apps","app":"*"},{"name":"engine","tree":true}]}"#;
        assert_eq!(
            read_protected(t),
            Some(vec!["apps".to_string(), "engine".to_string()])
        );
        assert_eq!(read_protected("{}"), None);
        assert_eq!(read_protected("nope"), None);
    }

    #[test]
    fn a_process_question_reads_no_file_and_keeps_when_the_protected_list_is_unread() {
        let src = LookSource::new(None, 501);
        let all = vec![proc(10, 1), proc(11, 1)];
        let j = src.judge_processes(&all, all.clone());
        assert_eq!(j, Judged { asked: 2, kept: 2 });
        assert_eq!(src.files_read, 0);
    }

    #[test]
    fn the_look_holds_the_home_and_the_command_lines_a_shipped_entry_protects() {
        let dir = std::env::temp_dir().join(format!("sj-lookloop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let facts = dir.join("facts.json");
        std::fs::write(&facts, r#"{"protected":[{"name":"apps","app":"*"}]}"#).unwrap();
        let src = LookSource::new(Some(facts), 501).with_home(Some("/h".into()));
        let mut app = proc(10, 1);
        app.command = "/Applications/Notes.app/Contents/MacOS/Notes".into();
        let all = vec![app.clone(), proc(11, 1)];
        let look = src.process_look(&all);
        assert_eq!(look.home.as_deref(), Some("/h"));
        assert_eq!(look.protected, Some(vec![app.command.clone()]));
        // Without a home folder the list stays unread and the judge keeps.
        let none = LookSource::new(src.facts.clone(), 501).process_look(&all);
        assert_eq!(none.protected, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_question_reads_only_new_or_old_processes() {
        let mut src = LookSource::new(None, 501);
        let mut asked = Vec::new();
        let mut read = |pid: i32| {
            asked.push(pid);
            ProcFiles {
                cwd: Some(format!("/w/{pid}")),
                open: Some(vec![format!("/o/{pid}/f")]),
            }
        };
        let mut all = vec![proc(10, 1), proc(11, 1)];
        let first = src.folder_look(&all, 1_000, &mut read);
        assert_eq!(first.cwds.as_ref().unwrap().len(), 2);
        assert!(!first.unreadable_may_be_in);
        // Within the time, with one new process: only the new one is read.
        all.push(proc(12, 5));
        let second = src.folder_look(&all, 2_000, &mut read);
        assert_eq!(second.open_paths.as_ref().unwrap().len(), 3);
        // A pid that came back with another start time is a new process; one that left is dropped.
        all = vec![proc(10, 9), proc(12, 5)];
        let third = src.folder_look(&all, 3_000, &mut read);
        assert_eq!(third.cwds.as_ref().unwrap().len(), 2);
        // After the time, every process is read again.
        let _ = src.folder_look(&all, 3_000 + FILES_TTL_MS, &mut read);
        assert_eq!(asked, vec![10, 11, 12, 10, 10, 12]);
        assert_eq!(src.files_read, 6);
    }

    #[test]
    fn a_part_that_cannot_be_read_marks_the_look_unreadable() {
        let mut src = LookSource::new(None, 501);
        let mut read = |pid: i32| {
            if pid == 10 {
                ProcFiles::default()
            } else {
                ProcFiles {
                    cwd: Some("/w".into()),
                    open: Some(vec![]),
                }
            }
        };
        let all = vec![proc(10, 1), proc(11, 1)];
        let look = src.folder_look(&all, 0, &mut read);
        assert!(look.unreadable_may_be_in);
        assert_eq!(look.cwds.unwrap(), vec!["/w".to_string()]);
    }
}
