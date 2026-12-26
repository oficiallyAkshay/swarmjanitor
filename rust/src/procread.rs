//! The loop's look at the processes: the working folder and the open files of each process of this user, read
//! by the caller's readers and kept between reads.
//!
//! The open files are the dear part, so they are read lazily: `refresh` reads the working folders (and the open files
//! of a process whose files were already read), and `ensure_files` reads the rest when a folder question gets as far
//! as asking about open files.
//!
//! Reading every process in full costs 38 to 41 ms on a Mac (about 36 ms of it the open files of some 4,700
//! descriptors), far over the one-hundredth bar. So a read is cut by what is already known, never by reading less
//! of the machine: a process the reader has not met (a new pid, or a start time it has not seen) is read at once;
//! a known process is read again only when its turn in the rotation comes (`ROTATE` reads, so each one is read
//! again within `ROTATE` re-reads); a process that has ended leaves the cache. A process of this user that cannot be
//! read at all sets `unreadable_may_be_in`, and the judge then keeps every folder, as it does for an unknown list.
//! A process of another user is not read (the Node engine's `lsof` run as the user does not see it either).

use crate::types::Process;
use std::collections::HashMap;

/// A known process is read again once in this many re-reads. A re-read runs every 60 s, so a known process's working
/// folder and open files may be up to `ROTATE` minutes old (one hour). A new process is always read at once.
pub const ROTATE: u64 = 60;

struct Entry {
    cwd: Option<String>,
    /// Not read yet (`None`), read and unreadable (`Some(None)`) or read (`Some(Some(paths))`). The open files cost
    /// four fifths of a read, so they are read only once a folder question needs them, and kept up after that.
    files: Option<Option<Vec<String>>>,
}

/// What one re-read did, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Read {
    pub processes: usize,
    pub fresh: usize,
    pub reread: usize,
}

/// The cache of what each process of this user showed when it was last read.
#[derive(Default)]
pub struct LookReader {
    known: HashMap<(i32, i64), Entry>,
    /// The full command line of each process of this user, read once when the process is first met.
    commands: HashMap<(i32, i64), Option<String>>,
    count: u64,
}

impl LookReader {
    /// Puts the full command line on each candidate of `uid` (a process `launchd` holds) and on every ancestor of
    /// one, and on no other process: read once for a process not met before, taken from the cache for a known one
    /// (a command line does not change), and dropped with the process. A line that cannot be read leaves the short
    /// name. The cost follows the candidates, a few, and not the process count, hundreds.
    pub fn apply_commands(
        &mut self,
        list: &mut [Process],
        uid: u32,
        line: &dyn Fn(i32) -> Option<String>,
    ) {
        let wanted: std::collections::HashSet<i32> =
            crate::readings::args_wanted(list, &crate::readings::orphan_of(uid))
                .into_iter()
                .collect();
        let mut next = HashMap::new();
        for p in list
            .iter_mut()
            .filter(|p| p.uid == uid && wanted.contains(&p.pid))
        {
            let key = (p.pid, p.started_ms);
            let got = match self.commands.remove(&key) {
                Some(g) => g,
                None => line(p.pid),
            };
            if let Some(l) = &got {
                p.command = l.clone();
            }
            next.insert(key, got);
        }
        self.commands = next;
    }

    /// Re-reads from `list` (every process): new ones at once, known ones in their turn, ended ones dropped.
    /// `cwd` and `files` read one process; the caller passes `sys::proc_cwd` and `sys::proc_open_paths`.
    pub fn refresh(
        &mut self,
        list: &[Process],
        uid: u32,
        cwd: &dyn Fn(i32) -> Option<String>,
        files: &dyn Fn(i32) -> Option<Vec<String>>,
    ) -> Read {
        let slot = self.count % ROTATE;
        self.count += 1;
        let mut out = Read::default();
        let mut next: HashMap<(i32, i64), Entry> = HashMap::new();
        for p in list.iter().filter(|p| p.uid == uid) {
            out.processes += 1;
            let key = (p.pid, p.started_ms);
            let old = self.known.remove(&key);
            let due = old.is_none() || (p.pid.unsigned_abs() as u64 % ROTATE) == slot;
            let entry = match old {
                Some(e) if !due => e,
                known => {
                    if known.is_some() {
                        out.reread += 1;
                    } else {
                        out.fresh += 1;
                    }
                    let loaded = known.as_ref().is_some_and(|e| e.files.is_some());
                    Entry {
                        cwd: cwd(p.pid),
                        files: loaded.then(|| files(p.pid)),
                    }
                }
            };
            next.insert(key, entry);
        }
        self.known = next;
        out
    }

    /// Reads the open files of each process whose files were not read yet. Gives how many were read.
    pub fn ensure_files(&mut self, files: &dyn Fn(i32) -> Option<Vec<String>>) -> usize {
        let mut n = 0;
        for ((pid, _), e) in self.known.iter_mut() {
            if e.files.is_none() {
                e.files = Some(files(*pid));
                n += 1;
            }
        }
        n
    }

    /// What the judge needs from what was read: the working folders, the open files, and whether a process of this user
    /// could not be read. The open files are `None` while any process's files are not read yet.
    pub fn gathered(&self) -> Gathered {
        let mut g = Gathered::default();
        let mut unread = false;
        for e in self.known.values() {
            match &e.cwd {
                Some(c) if !c.is_empty() => g.cwds.push(c.clone()),
                Some(_) => {}
                None => g.unreadable = true,
            }
            match &e.files {
                None => unread = true,
                Some(None) => g.unreadable = true,
                Some(Some(f)) => g.open_paths.extend(f.iter().cloned()),
            }
        }
        g.open_complete = !unread;
        g
    }
}

/// What a `LookReader` holds, in the shape the look is built from.
#[derive(Debug, Default)]
pub struct Gathered {
    pub cwds: Vec<String>,
    pub open_paths: Vec<String>,
    /// False while some process's open files were not read.
    pub open_complete: bool,
    pub unreadable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn proc(pid: i32, started: i64, uid: u32) -> Process {
        Process {
            pid,
            uid,
            started_ms: started,
            command: format!("p{pid}"),
            ..Process::default()
        }
    }

    fn child(pid: i32, ppid: i32, uid: u32) -> Process {
        Process {
            ppid,
            ..proc(pid, 1, uid)
        }
    }

    #[test]
    fn only_candidates_and_their_ancestors_have_their_command_line_read() {
        // 5 and 6 are held by launchd (candidates); 8 is a plain child of 5; 9 is another user's orphan.
        let mut list = vec![
            child(5, 1, 7),
            child(6, 1, 7),
            child(8, 5, 7),
            child(9, 1, 9),
        ];
        let asked = std::cell::RefCell::new(Vec::new());
        let line = |pid: i32| {
            asked.borrow_mut().push(pid);
            Some(format!("full {pid}"))
        };
        let mut r = LookReader::default();
        r.apply_commands(&mut list, 7, &line);
        let mut got = asked.borrow().clone();
        got.sort();
        assert_eq!(got, vec![5, 6]);
        assert_eq!(list[2].command, "p8");
        assert_eq!(list[3].command, "p9");
    }

    #[test]
    fn a_command_line_is_read_once_for_each_process() {
        let mut list = vec![child(5, 1, 7), child(6, 1, 9)];
        let reads = Cell::new(0);
        let line = |pid: i32| {
            reads.set(reads.get() + 1);
            Some(format!("full {pid}"))
        };
        let mut r = LookReader::default();
        r.apply_commands(&mut list, 7, &line);
        r.apply_commands(&mut list, 7, &line);
        assert_eq!(reads.get(), 1);
        assert_eq!(list[0].command, "full 5");
        assert_ne!(list[1].command, "full 6");
    }

    #[test]
    fn a_new_process_is_read_at_once_and_a_known_one_only_in_its_turn() {
        let reads = Cell::new(0);
        let cwd = |_: i32| {
            reads.set(reads.get() + 1);
            Some("/work".to_string())
        };
        let files = |_: i32| Some(vec!["/work/a".to_string()]);
        let list: Vec<Process> = (120..130).map(|p| proc(p, 1, 7)).collect();
        let mut r = LookReader::default();
        let first = r.refresh(&list, 7, &cwd, &files);
        assert_eq!((first.fresh, first.reread, reads.get()), (10, 0, 10));
        // The next re-read is slot 1: only the pid that is 1 mod ROTATE is read again.
        let second = r.refresh(&list, 7, &cwd, &files);
        assert_eq!((second.fresh, second.reread), (0, 1));
        assert_eq!(reads.get(), 11);
        // Within ROTATE re-reads after the first, every process was read again once.
        for _ in 0..ROTATE - 1 {
            r.refresh(&list, 7, &cwd, &files);
        }
        assert_eq!(reads.get(), 10 + 10);
    }

    #[test]
    fn a_steady_re_read_reads_about_one_process_in_sixty_so_it_stays_under_the_cpu_bar() {
        let reads = Cell::new(0);
        let cwd = |_: i32| {
            reads.set(reads.get() + 1);
            Some("/work".to_string())
        };
        let files = |_: i32| Some(Vec::new());
        // 520 processes, as on the dev Mac: consecutive pids spread evenly over the rotation.
        let list: Vec<Process> = (1000..1520).map(|p| proc(p, 1, 7)).collect();
        let mut r = LookReader::default();
        r.refresh(&list, 7, &cwd, &files);
        reads.set(0);
        let again = r.refresh(&list, 7, &cwd, &files);
        assert!(
            again.reread <= 520 / 60 + 1,
            "{} known processes read again",
            again.reread
        );
        assert_eq!(reads.get(), again.reread);
    }

    #[test]
    fn a_restarted_pid_is_a_new_process_and_an_ended_one_leaves() {
        let cwd = |_: i32| Some("/w".to_string());
        let files = |_: i32| Some(Vec::new());
        let mut r = LookReader::default();
        r.refresh(&[proc(5, 1, 7), proc(6, 1, 7)], 7, &cwd, &files);
        let again = r.refresh(&[proc(5, 2, 7)], 7, &cwd, &files);
        assert_eq!((again.fresh, again.processes), (1, 1));
        assert_eq!(r.known.len(), 1);
    }

    #[test]
    fn processes_of_another_user_are_not_read() {
        let cwd = |_: i32| panic!("no read for another user");
        let files = |_: i32| panic!("no read for another user");
        let mut r = LookReader::default();
        let got = r.refresh(&[proc(1, 1, 0)], 7, &cwd, &files);
        assert_eq!(got.processes, 0);
    }

    #[test]
    fn an_unreadable_process_of_this_user_keeps_every_folder() {
        let cwd = |_: i32| None;
        let files = |_: i32| Some(Vec::new());
        let list = [proc(9, 1, 7)];
        let mut r = LookReader::default();
        r.refresh(&list, 7, &cwd, &files);
        assert!(r.gathered().unreadable);
        let ok = |_: i32| Some("/w".to_string());
        let mut r = LookReader::default();
        r.refresh(&list, 7, &ok, &files);
        r.ensure_files(&files);
        let got = r.gathered();
        assert!(!got.unreadable);
        assert!(got.open_complete);
        assert_eq!(got.cwds, vec!["/w".to_string()]);
    }
}
