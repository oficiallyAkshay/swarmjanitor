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
    seen: HashMap<(i32, i64), (i64, ProcFiles)>,
    home: String,
    /// The full command lines already read, by process (pid and start time name one process for good). A command
    /// line does not change while a process lives, so the kernel is asked once for each process that matters.
    lines: HashMap<(i32, i64), String>,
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
        })
        .collect()
}

impl LookSource {
    /// `facts` is the `facts.json` that holds the protected list; with none, the list is unread and the judge keeps.
    pub fn new(facts: Option<PathBuf>, uid: u32, home: &str) -> Self {
        LookSource {
            facts,
            uid,
            home: home.to_string(),
            lines: HashMap::new(),
            seen: HashMap::new(),
            files_read: 0,
        }
    }

    fn protected(&self) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(self.facts.as_ref()?).ok()?;
        read_protected(&text)
    }

    /// The look for a process question: the process list and the protected list. No file is read.
    pub fn process_look(&self, all: &[Process]) -> Look {
        Look {
            read: true,
            user_id: self.uid,
            procs: Some(refs(all)),
            protected: self.protected(),
            protected_entries: Some(crate::protected::default_entries()),
            home: self.home.clone(),
            ..Look::default()
        }
    }

    /// The process list for the judge. A full command line is read (once, then kept) only for the candidates and the
    /// processes above them, the only ones the judge matches against the protected entries; every other process keeps
    /// its short name. A process that is gone is let go.
    fn with_lines(
        &mut self,
        candidates: &[Process],
        all: Vec<Process>,
        read: &mut dyn FnMut(i32, &str) -> String,
    ) -> Vec<ProcRef> {
        let by_pid: HashMap<i32, i32> = all.iter().map(|p| (p.pid, p.ppid)).collect();
        let mut wanted = std::collections::HashSet::new();
        for c in candidates {
            let mut pid = c.pid;
            while pid > 1 && wanted.insert(pid) {
                match by_pid.get(&pid) {
                    Some(&up) => pid = up,
                    None => break,
                }
            }
        }
        let mut kept = HashMap::new();
        let list = all
            .into_iter()
            .map(|p| {
                let command = if wanted.contains(&p.pid) {
                    let key = (p.pid, p.started_ms);
                    let line = self
                        .lines
                        .remove(&key)
                        .unwrap_or_else(|| read(p.pid, &p.command));
                    kept.insert(key, line.clone());
                    line
                } else {
                    p.command
                };
                ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command,
                }
            })
            .collect();
        self.lines = kept;
        list
    }

    /// Asks the judge about each candidate process. The candidates are part of `all`, which the look takes over.
    pub fn judge_processes(&mut self, candidates: &[Process], all: Vec<Process>) -> Judged {
        self.judge_processes_with(candidates, all, &mut crate::readings::command_line)
    }

    /// As `judge_processes`, with `read` giving the full command line of a process (its pid and short name).
    pub fn judge_processes_with(
        &mut self,
        candidates: &[Process],
        all: Vec<Process>,
        read: &mut dyn FnMut(i32, &str) -> String,
    ) -> Judged {
        let procs = self.with_lines(candidates, all, read);
        let look = Look {
            procs: Some(procs),
            ..self.process_look(&[])
        };
        let by_pid: HashMap<i32, &str> = look
            .procs
            .iter()
            .flatten()
            .map(|r| (r.pid, r.command.as_str()))
            .collect();
        let mut out = Judged::default();
        for c in candidates {
            out.asked += 1;
            let mut p = c.clone();
            if let Some(line) = by_pid.get(&p.pid) {
                p.command = (*line).to_string();
            }
            if judge_with(&Item::Process(p, OwnerAnswer::Unknown), &look).is_keep() {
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
        let mut src = LookSource::new(None, 501, "/Users/x");
        let all = vec![proc(10, 1), proc(11, 1)];
        let j = src.judge_processes(&all, all.clone());
        assert_eq!(j, Judged { asked: 2, kept: 2 });
        assert_eq!(src.files_read, 0);
    }

    #[test]
    fn the_judge_reads_full_command_lines_of_candidates_and_their_parents_only() {
        let mut src = LookSource::new(None, 501, "/Users/x");
        let p = |pid, ppid, comm: &str| Process {
            pid,
            ppid,
            uid: 501,
            started_ms: 1,
            command: comm.to_string(),
            ..Process::default()
        };
        // 10 is a session, 11 runs under it, 12 is an app, 13 is a stray, 14 is an unrelated process.
        let all = vec![
            p(10, 1, "claude"),
            p(11, 10, "node"),
            p(12, 1, "Notes"),
            p(13, 1, "node"),
            p(14, 1, "other"),
        ];
        let cands = vec![all[1].clone(), all[2].clone(), all[3].clone()];
        let mut asked = Vec::new();
        let mut read = |pid: i32, comm: &str| {
            asked.push(pid);
            match pid {
                10 => "claude --resume".to_string(),
                12 => "/Users/x/Applications/Notes.app/Contents/MacOS/Notes".to_string(),
                _ => comm.to_string(),
            }
        };
        // Without the protected list file the judge keeps all three; the lines are still read for them alone.
        let j = src.judge_processes_with(&cands, all.clone(), &mut read);
        assert_eq!(j, Judged { asked: 3, kept: 3 });
        asked.sort();
        assert_eq!(asked, vec![10, 11, 12, 13]);
        // A second turn takes the lines from the cache and asks the kernel for no process again.
        let mut again = |_: i32, _: &str| panic!("read twice");
        src.judge_processes_with(&cands, all.clone(), &mut again);
        // A turn with no candidate lets the cache go.
        src.judge_processes_with(&[], all, &mut again);
        assert!(src.lines.is_empty());
    }

    #[test]
    fn a_folder_question_reads_only_new_or_old_processes() {
        let mut src = LookSource::new(None, 501, "/Users/x");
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
        let mut src = LookSource::new(None, 501, "/Users/x");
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
