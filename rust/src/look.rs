//! The loop's own look: what the judge is told about the machine, read. The working
//! folders and open files of the live processes come from `proc_pidinfo` (`sys::proc_paths`), the process list from
//! the kernel table, the protected list from the user's `rules.json`, the session records from their folder, and git's
//! answer from the checkout's own `.git` entry, or from one guarded git run for a checkout. A part that cannot be read stays `None` and keeps the item.
//!
//! `verdict_hit` turns the judge's keep into a cache entry the Node engine reads back; it caches only the keeps whose
//! question is known, and never a removal: the loop writes no verdict that could remove anything.

use crate::cache::{aging_until, Hit, OwnKeep};
use crate::json::{parse, Json};
use crate::judge::{self, Look};
use crate::types::{GitAnswer, Item, ProcRef, Process, Verdict};
use crate::{PathsError, ProcPaths};
use std::path::Path;

/// The apps the user added to the protected list: the `protected` array of `rules.json`, as text entries. A missing
/// file is an empty list; a file that cannot be read or is not JSON is `None`, which keeps every item.
pub fn user_protected(dir: &Path) -> Option<Vec<String>> {
    let text = match std::fs::read_to_string(dir.join("rules.json")) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let Json::Obj(_) = parse(&text)? else {
        return None;
    };
    let list = parse(&text)?;
    match list.get("protected") {
        None => Some(Vec::new()),
        Some(Json::Arr(a)) => Some(
            a.iter()
                .filter_map(|e| e.as_str().map(String::from))
                .collect(),
        ),
        Some(_) => None,
    }
}

/// Everything the look reads from the machine, handed in so a test gives it fixed.
pub struct Readings<'a> {
    pub now_ms: i64,
    pub idle_days: i64,
    pub low_space: bool,
    pub uid: u32,
    /// Every process; empty when the table could not be read.
    pub procs: Vec<Process>,
    pub read_paths: &'a dyn Fn(i32) -> Result<ProcPaths, PathsError>,
    pub protected: Option<Vec<String>>,
    pub home: String,
    pub owners_readable: bool,
}

/// The look of one turn. `read` is false when the process list is empty (the judge then keeps every item).
pub fn take_look(r: &Readings) -> Look {
    if r.procs.is_empty() {
        return Look::default();
    }
    let (mut cwds, mut open) = (Vec::new(), Vec::new());
    let mut unreadable = false;
    for p in &r.procs {
        match (r.read_paths)(p.pid) {
            Ok(found) => {
                cwds.extend(found.cwd);
                open.extend(found.open);
            }
            Err(PathsError::Gone) => {}
            // Another user's process is not listed to this user; one of this user's that is refused may be anywhere.
            Err(PathsError::Refused) => unreadable |= p.uid == r.uid && p.pid > 1,
        }
    }
    // The first process of the table is launchd: it started when the Mac did.
    let boot_ms = r
        .procs
        .iter()
        .find(|p| p.pid == 1)
        .map_or(0, |p| p.started_ms);
    Look {
        read: true,
        now_ms: r.now_ms,
        boot_ms,
        idle_days: r.idle_days,
        low_space: r.low_space,
        user_id: r.uid,
        owners_readable: r.owners_readable,
        cwds: Some(cwds),
        open_paths: Some(open),
        unreadable_may_be_in: unreadable,
        procs: Some(
            r.procs
                .iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command.clone(),
                })
                .collect(),
        ),
        protected: r.protected.clone(),
        home: r.home.clone(),
        ..Look::default()
    }
}

/// What git says of a folder: a folder with no `.git` entry is no checkout and needs no program; a checkout is asked
/// of git itself (`owners::command::git_checkout_answer`), and a failure is `Unknown`.
pub fn git_answer(path: &str) -> GitAnswer {
    match std::fs::symlink_metadata(Path::new(path).join(".git")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GitAnswer::NotARepo,
        _ => crate::owners::command::git_checkout_answer(path),
    }
}

/// The question number of the keeps whose text names it; `None` for any other, which is not cached.
fn question_of(keep: &str) -> Option<u8> {
    if keep.starts_with("it is protected (") {
        Some(5)
    } else if keep == "a git checkout with local changes"
        || keep.starts_with("a git checkout with commits")
    {
        Some(4)
    } else {
        None
    }
}

/// The cache entry of a verdict, with the folder's print, or `None` when it is not cached: a removal, a keep that says
/// something could not be read, a keep that ends while the item stays the same, and a keep with no known question.
pub fn verdict_hit(path: &str, verdict: &Verdict, print: String, now: i64) -> Option<Hit> {
    let Verdict::Keep(why) = verdict else {
        return None;
    };
    let question = question_of(why)?;
    if crate::cache::transient_keep(why) || crate::cache::while_keep(why, question) {
        return None;
    }
    Some(Hit::Own(OwnKeep {
        keep: why.clone(),
        question,
        print,
        until: aging_until(path, now, crate::consts::AGING_MS),
        extra: Vec::new(),
    }))
}

/// The judge's answer for one folder under `look`, with git read from the folder's own entry.
pub fn judge_folder(folder: crate::types::Folder, look: &Look) -> Verdict {
    let git = git_answer(&folder.path);
    judge::judge_with(
        &Item::Folder(folder, crate::types::OwnerAnswer::Unknown, git),
        look,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, uid: u32, command: &str) -> Process {
        Process {
            pid,
            uid,
            command: command.into(),
            started_ms: 1000 + pid as i64,
            ..Process::default()
        }
    }

    #[test]
    fn the_look_holds_the_folders_and_open_files_of_live_processes() {
        let read = |pid: i32| match pid {
            1 => Ok(ProcPaths::default()),
            100 => Ok(ProcPaths {
                cwd: Some("/work/a".into()),
                open: vec!["/work/b/f".into()],
            }),
            200 => Err(PathsError::Gone),
            _ => Err(PathsError::Refused),
        };
        let r = Readings {
            now_ms: 5,
            idle_days: 7,
            low_space: false,
            uid: 501,
            procs: vec![
                proc(1, 0, "launchd"),
                proc(100, 501, "node"),
                proc(200, 501, "x"),
                proc(300, 0, "root"),
            ],
            read_paths: &read,
            protected: Some(vec!["Slack".into()]),
            home: String::new(),
            owners_readable: true,
        };
        let look = take_look(&r);
        assert!(look.read);
        assert_eq!(look.cwds, Some(vec!["/work/a".to_string()]));
        assert_eq!(look.open_paths, Some(vec!["/work/b/f".to_string()]));
        assert!(
            !look.unreadable_may_be_in,
            "another user's refusal and a gone process do not count"
        );
        assert_eq!(look.boot_ms, 1001);
        assert_eq!(look.protected, Some(vec!["Slack".to_string()]));
        let own_refused = |_: i32| Err(PathsError::Refused);
        let r2 = Readings {
            read_paths: &own_refused,
            ..r
        };
        assert!(take_look(&r2).unreadable_may_be_in);
    }

    #[test]
    fn an_empty_process_list_gives_a_look_nobody_took() {
        let read = |_: i32| Ok(ProcPaths::default());
        let r = Readings {
            now_ms: 0,
            idle_days: 7,
            low_space: false,
            uid: 1,
            procs: vec![],
            read_paths: &read,
            protected: None,
            home: String::new(),
            owners_readable: true,
        };
        assert!(!take_look(&r).read);
    }

    #[test]
    fn the_protected_list_is_the_users_apps_and_a_bad_file_is_unreadable() {
        let dir = std::env::temp_dir().join(format!("sj-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(user_protected(&dir), Some(vec![]));
        std::fs::write(
            dir.join("rules.json"),
            r#"{"protected":["Slack","Zed"],"x":1}"#,
        )
        .unwrap();
        assert_eq!(
            user_protected(&dir),
            Some(vec!["Slack".into(), "Zed".into()])
        );
        std::fs::write(dir.join("rules.json"), "{not json").unwrap();
        assert_eq!(user_protected(&dir), None);
        std::fs::write(dir.join("rules.json"), r#"{"protected":"Slack"}"#).unwrap();
        assert_eq!(user_protected(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_is_answered_from_the_dot_git_entry_alone() {
        let dir = std::env::temp_dir().join(format!("sj-look-git-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("co/.git")).unwrap();
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        assert_eq!(
            git_answer(dir.join("plain").to_str().unwrap()),
            GitAnswer::NotARepo
        );
        assert_eq!(
            git_answer(dir.join("co").to_str().unwrap()),
            GitAnswer::Unknown
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_known_keeps_are_cached_and_a_removal_never() {
        let keep = Verdict::Keep("it is protected (Slack)".into());
        match verdict_hit("/a/b", &keep, "p".into(), 1000) {
            Some(Hit::Own(o)) => assert_eq!((o.question, o.print.as_str()), (5, "p")),
            other => panic!("{other:?}"),
        }
        assert!(verdict_hit("/a/b", &Verdict::Remove("x".into()), "p".into(), 0).is_none());
        let unread = Verdict::Keep("the protected list cannot be read".into());
        assert!(verdict_hit("/a/b", &unread, "p".into(), 0).is_none());
        let lately = Verdict::Keep("changed too recently".into());
        assert!(verdict_hit("/a/b", &lately, "p".into(), 0).is_none());
    }

    #[test]
    fn a_protected_folder_is_judged_to_a_keep_that_is_cached() {
        let dir = std::env::temp_dir().join(format!("sj-look-j-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_str().unwrap().to_string();
        let look = Look {
            read: true,
            now_ms: i64::MAX / 2,
            idle_days: 7,
            owners_readable: true,
            cwds: Some(vec![]),
            open_paths: Some(vec![]),
            procs: Some(vec![]),
            protected: Some(vec![path.clone()]),
            ..Look::default()
        };
        let f = crate::types::Folder {
            path: path.clone(),
            ..Default::default()
        };
        let v = judge_folder(f, &look);
        assert!(
            matches!(verdict_hit(&path, &v, "p".into(), 0), Some(Hit::Own(_))),
            "{v:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
