//! The loop's own look: the `judge::Look` the loop builds for itself from the process list it reads, so the verdicts
//! of its walk need no help from the Node engine. What the loop cannot read yet (working folders and open files of
//! processes, the protected list and the rule registry, the owner readers) stays `None` or empty, and the judge keeps
//! an item whose look is unread. So this look can keep more than Node's look and never removes more. The loop only logs
//! what it judged; it acts on nothing and writes no `cache.json`.

use crate::judge::{judge_asked, Look, DEFAULT_IDLE_DAYS, LOW_SPACE_IDLE_DAYS};
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, ProcRef, Process, Verdict};

/// What the loop knows when it takes a look.
pub struct Reading {
    pub now_ms: i64,
    pub boot_ms: i64,
    pub user_id: u32,
    pub low_space: bool,
    pub processes: Vec<Process>,
    pub home: String,
}

/// The look for one walk. Everything the loop does not read yet is left unread, so the judge keeps what needs it.
pub fn take_look(r: Reading) -> Look {
    Look {
        read: true,
        now_ms: r.now_ms,
        boot_ms: r.boot_ms,
        idle_days: if r.low_space {
            LOW_SPACE_IDLE_DAYS
        } else {
            DEFAULT_IDLE_DAYS
        },
        low_space: r.low_space,
        user_id: r.user_id,
        owners_readable: false,
        cwds: None,
        open_paths: None,
        unreadable_may_be_in: true,
        procs: Some(
            r.processes
                .into_iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command,
                })
                .collect(),
        ),
        protected: None,
        protected_entries: Some(crate::protected::default_entries()),
        home: r.home,
        never_reached: Vec::new(),
        system_flagged: Vec::new(),
    }
}

/// The tally of one judging.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Judged {
    pub keep: usize,
    pub remove: usize,
}

/// Judges each folder named, as the walk's slow pass asked, under `look`: the folder's own change time is read from
/// the disk, the owner and git answers stay unknown. Only a count comes back; a `Remove` is never acted on.
pub fn judge_folders<'a>(paths: impl IntoIterator<Item = &'a String>, look: &Look) -> Judged {
    let mut out = Judged::default();
    for path in paths {
        let mtime_ms = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        let folder = Folder {
            path: path.clone(),
            mtime_ms,
            size_bytes: 0,
        };
        let item = Item::Folder(folder, OwnerAnswer::Unknown, GitAnswer::Unknown);
        match judge_asked(&item, look).0 {
            Verdict::Keep(_) => out.keep += 1,
            Verdict::Remove(_) => out.remove += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(low: bool) -> Reading {
        Reading {
            now_ms: 1_000_000_000_000,
            boot_ms: 900_000_000_000,
            user_id: 501,
            low_space: low,
            home: "/Users/me".into(),
            processes: vec![Process {
                pid: 7,
                ppid: 1,
                uid: 501,
                command: "node".into(),
                ..Process::default()
            }],
        }
    }

    #[test]
    fn the_look_holds_the_process_list_and_leaves_the_unread_parts_unread() {
        let look = take_look(reading(false));
        assert!(look.read && look.cwds.is_none() && look.protected.is_none());
        assert_eq!(look.procs.as_ref().unwrap()[0].pid, 7);
        assert_eq!(look.idle_days, DEFAULT_IDLE_DAYS);
        assert_eq!(take_look(reading(true)).idle_days, LOW_SPACE_IDLE_DAYS);
    }

    #[test]
    fn a_folder_judged_under_an_unread_look_is_kept_never_removed() {
        let dir = std::env::temp_dir().join(format!("sj-ownlook-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap().to_string();
        let look = take_look(reading(false));
        let got = judge_folders([&path, &"/no/such/folder".to_string()], &look);
        assert_eq!(got, Judged { keep: 2, remove: 0 });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
