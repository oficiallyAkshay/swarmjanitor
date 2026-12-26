//! The owner readers the loop loads: the desktop and headless session readers, and the process reader. The loop asks
//! them through `ask_readers`, so a reader that says `not mine` no longer hides one that says `yes`. A reader whose
//! records cannot be read is left out; with none loaded the answer stays `Unknown` and the judge keeps the item.
//! Boards and owner commands are handed in by the caller as more readers (`ask_with`).

use super::desktop::{DesktopCache, DesktopOwner};
use super::headless::HeadlessOwner;
use super::process::ProcessOwner;
use super::transcripts::Transcripts;
use super::{ask_readers, Answer, Item, NamedReader};
use crate::types::{Folder, OwnerAnswer, Process};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Where the session records live. Each is optional: a missing one leaves its reader out.
#[derive(Debug, Clone, Default)]
pub struct OwnerPaths {
    /// The desktop app's sessions folder.
    pub desktop_sessions: Option<String>,
    /// The desktop app's registry file of folders.
    pub desktop_registry: Option<String>,
    /// The folder of headless session files.
    pub headless_sessions: Option<String>,
    /// The transcript history folder.
    pub history: Option<String>,
    /// The file the transcript folder list is kept in.
    pub history_store: Option<String>,
    /// The boards and owner commands `settings.json` names, asked after the session readers.
    pub named: crate::settings::OwnerSettings,
}

impl OwnerPaths {
    /// The places the desktop app and Claude keep their records on a Mac, under `home`.
    pub fn for_home(home: &str) -> OwnerPaths {
        let home = home.trim_end_matches('/');
        let app = format!("{home}/Library/Application Support/Claude");
        OwnerPaths {
            desktop_sessions: Some(format!("{app}/claude-code-sessions")),
            desktop_registry: Some(format!("{app}/git-worktrees.json")),
            headless_sessions: Some(format!("{home}/.claude/sessions")),
            history: Some(format!("{home}/.claude/projects")),
            history_store: None,
            named: Default::default(),
        }
    }
}

/// The loaded readers. Keep one for the life of the loop, so the caches live between looks.
#[derive(Default)]
pub struct OwnerSet {
    desktop: Option<DesktopOwner>,
    headless: Option<HeadlessOwner>,
    process: Option<ProcessOwner>,
    desktop_cache: DesktopCache,
    headless_seen: HashMap<String, Option<String>>,
    named: super::NamedOwners,
}

impl OwnerSet {
    /// Loads the readers once per look. `procs` is the process list (also what says a headless session runs).
    pub fn load(paths: &OwnerPaths, procs: &[Process]) -> OwnerSet {
        let mut set = OwnerSet {
            named: super::NamedOwners::new(&paths.named),
            ..OwnerSet::default()
        };
        let history = paths.history.as_deref().map(|dir| {
            Rc::new(RefCell::new(Transcripts::new(
                dir,
                paths.history_store.as_deref(),
            )))
        });
        if let (Some(dir), Some(history)) = (paths.desktop_sessions.as_deref(), &history) {
            set.desktop = DesktopOwner::new(
                dir,
                paths.desktop_registry.as_deref(),
                &mut set.desktop_cache,
                history.clone(),
            )
            .ok();
        }
        if let (Some(dir), Some(history)) = (paths.headless_sessions.as_deref(), &history) {
            let alive = |pid: i32| procs.iter().any(|p| p.pid == pid);
            set.headless =
                HeadlessOwner::new(dir, &mut set.headless_seen, &alive, history.clone()).ok();
        }
        if !procs.is_empty() {
            set.process = Some(ProcessOwner::new(procs));
        }
        if let Some(history) = &history {
            history.borrow_mut().end_look();
        }
        set
    }

    /// Why a named board could not be read, when one could not.
    pub fn unreadable(&self) -> Option<&str> {
        self.named.unreadable()
    }

    /// How many readers loaded.
    pub fn loaded(&self) -> usize {
        usize::from(self.desktop.is_some())
            + usize::from(self.headless.is_some())
            + usize::from(self.process.is_some())
    }

    /// The owner of an item: the desktop and headless readers first, then `extra` (boards, owner commands).
    pub fn ask_with(&mut self, item: &Item, extra: &mut [NamedReader]) -> OwnerAnswer {
        let (has_desktop, has_headless) = (self.desktop.is_some(), self.headless.is_some());
        let mut d = |i: &Item| self.desktop.as_mut().map_or(Answer::NotMine, |o| o.ask(i));
        let mut h = |i: &Item| self.headless.as_mut().map_or(Answer::NotMine, |o| o.ask(i));
        let mut readers: Vec<NamedReader> = Vec::new();
        if has_desktop {
            let r: NamedReader = ("the desktop app", &mut d);
            readers.push(r);
        }
        if has_headless {
            let r: NamedReader = ("a headless session", &mut h);
            readers.push(r);
        }
        let failed = std::cell::Cell::new(false);
        let named = &self.named;
        let mut n = |i: &Item| named.answer(i, &super::start, &failed);
        if named.has_readers() {
            let r: NamedReader = ("a board or owner command", &mut n);
            readers.push(r);
        }
        for r in extra.iter_mut() {
            readers.push((r.0, &mut *r.1));
        }
        let answer = ask_readers(&mut readers, item);
        drop(readers);
        named.settle(answer, failed.get())
    }

    /// The owner of a process asked of every loaded reader in order: the desktop and headless session readers first,
    /// then its parent process. A `not mine` of one reader no longer hides a firm answer of another.
    pub fn of_process_all(&mut self, process: &Process) -> OwnerAnswer {
        let item = Item {
            path: process.command.clone(),
            pid: Some(process.pid),
            session_pid: Some(process.ppid),
            ..Item::default()
        };
        let reader = self.process.take();
        let mut ask = |i: &Item| reader.as_ref().map_or(Answer::NotMine, |r| r.ask(i));
        let mut extra: Vec<NamedReader> = Vec::new();
        if reader.is_some() {
            let r: NamedReader = ("its parent process", &mut ask);
            extra.push(r);
        }
        let answer = self.ask_with(&item, &mut extra);
        drop(extra);
        self.process = reader;
        answer
    }

    /// Counts the answers for a process list: `(mine, over, not mine, unknown)`.
    pub fn count_processes(&mut self, list: &[Process]) -> (usize, usize, usize, usize) {
        let mut c = (0, 0, 0, 0);
        for p in list {
            match self.of_process_all(p) {
                OwnerAnswer::Mine { .. } => c.0 += 1,
                OwnerAnswer::Over { .. } => c.1 += 1,
                OwnerAnswer::NotMine => c.2 += 1,
                OwnerAnswer::Unknown => c.3 += 1,
            }
        }
        c
    }

    pub fn of_folder(&mut self, folder: &Folder) -> OwnerAnswer {
        let item = Item {
            path: folder.path.clone(),
            ..Item::default()
        };
        self.ask_with(&item, &mut [])
    }

    /// The owner of a process, from the process list alone.
    pub fn of_process(&self, process: &Process) -> OwnerAnswer {
        let Some(reader) = &self.process else {
            return OwnerAnswer::Unknown;
        };
        let item = Item {
            pid: Some(process.pid),
            ..Item::default()
        };
        let mut ask = |i: &Item| reader.ask(i);
        let mut readers: [NamedReader; 1] = [("its parent process", &mut ask)];
        ask_readers(&mut readers, &item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-set-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn proc(pid: i32, ppid: i32) -> Process {
        Process {
            pid,
            ppid,
            ..Process::default()
        }
    }

    #[test]
    fn nothing_loaded_knows_nothing() {
        let mut set = OwnerSet::load(&OwnerPaths::default(), &[]);
        assert_eq!(set.loaded(), 0);
        let f = Folder {
            path: "/w/a".into(),
            ..Folder::default()
        };
        assert_eq!(set.of_folder(&f), OwnerAnswer::Unknown);
        assert_eq!(set.of_process(&proc(5, 4)), OwnerAnswer::Unknown);
    }

    #[test]
    fn a_headless_session_that_ended_makes_its_folder_over_beside_a_not_mine_board() {
        let dir = temp("headless");
        let sessions = dir.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        // A real folder: an item whose path cannot be read counts as named by another record.
        let work = dir.join("work").join("a");
        fs::create_dir_all(&work).unwrap();
        let work = work.to_str().unwrap().to_string();
        fs::write(
            sessions.join("a.json"),
            format!(r#"{{"pid":999,"sessionId":"s1","cwd":"{work}","entrypoint":"sdk-cli"}}"#),
        )
        .unwrap();
        let history = dir.join("history");
        fs::create_dir_all(&history).unwrap();
        let paths = OwnerPaths {
            headless_sessions: sessions.to_str().map(str::to_string),
            history: history.to_str().map(str::to_string),
            ..OwnerPaths::default()
        };
        let mut set = OwnerSet::load(&paths, &[proc(1, 0)]);
        assert_eq!(set.loaded(), 2);
        let item = Item {
            path: work.clone(),
            ..Item::default()
        };
        let mut board = |_: &Item| Answer::NotMine;
        let mut extra: [NamedReader; 1] = [("a board", &mut board)];
        assert_eq!(
            set.ask_with(&item, &mut extra),
            OwnerAnswer::Over {
                who: "a headless session".into()
            }
        );
        // The same session running keeps the folder.
        let mut set = OwnerSet::load(&paths, &[proc(999, 1)]);
        assert!(matches!(
            set.ask_with(&item, &mut []),
            OwnerAnswer::Mine { .. }
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_process_with_a_gone_parent_is_over_not_unknown_when_readers_load() {
        let dir = temp("procs");
        let history = dir.join("history");
        fs::create_dir_all(&history).unwrap();
        let paths = OwnerPaths {
            history: history.to_str().map(str::to_string),
            ..OwnerPaths::default()
        };
        // Pid 5's parent is gone (over); pid 6 hangs under pid 5, which runs (mine); pid 7 is not in the list (not mine).
        let list = [proc(5, 77), proc(6, 5)];
        let mut set = OwnerSet::load(&paths, &list);
        let (mine, over, not_mine, unknown) = set.count_processes(&list);
        assert_eq!((mine, over, not_mine, unknown), (1, 1, 0, 0));
        assert_eq!(set.of_process_all(&proc(7, 5)), OwnerAnswer::NotMine);
        let mut none = OwnerSet::load(&OwnerPaths::default(), &[]);
        assert_eq!(none.count_processes(&list), (0, 0, 0, 2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_paths_of_a_home_name_the_four_record_places() {
        let p = OwnerPaths::for_home("/Users/x/");
        assert_eq!(
            p.headless_sessions.as_deref(),
            Some("/Users/x/.claude/sessions")
        );
        assert_eq!(p.history.as_deref(), Some("/Users/x/.claude/projects"));
        assert!(p
            .desktop_sessions
            .unwrap()
            .ends_with("Application Support/Claude/claude-code-sessions"));
    }

    #[test]
    fn the_process_reader_names_a_gone_parent() {
        let set = OwnerSet::load(&OwnerPaths::default(), &[proc(5, 77), proc(6, 1)]);
        assert!(matches!(
            set.of_process(&proc(5, 77)),
            OwnerAnswer::Over { .. }
        ));
    }

    #[test]
    fn an_owner_command_named_in_settings_is_asked_by_the_loop_set() {
        let folder = Folder {
            path: "/x/folder".into(),
            ..Folder::default()
        };
        let named = |script: &str| crate::settings::OwnerSettings {
            owner_commands: vec![vec!["/bin/sh".into(), "-c".into(), script.into()]],
            ..Default::default()
        };
        let load = |script: &str| {
            let paths = OwnerPaths {
                named: named(script),
                ..OwnerPaths::default()
            };
            OwnerSet::load(&paths, &[])
        };
        assert!(matches!(
            load("echo no").of_folder(&folder),
            OwnerAnswer::Mine { .. }
        ));
        assert!(matches!(
            load("echo yes").of_folder(&folder),
            OwnerAnswer::Over { .. }
        ));
        assert_eq!(load("exit 3").of_folder(&folder), OwnerAnswer::Unknown);
    }
}
