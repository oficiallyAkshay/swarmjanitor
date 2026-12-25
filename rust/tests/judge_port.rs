//! The judge's rules and folder questions (port of `questions` in `src/judge.mjs`, the `no-rule-folder` and
//! `no-rule-process` rules): in use, unsaved work, changed lately, system flags and the look they read.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use swarmjanitor::judge::{judge, judge_asked, judge_with, lifts_at, Look};
use swarmjanitor::types::*;

const DAY: i64 = 24 * 60 * 60_000;

fn scratch(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-judge-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn old_dir(name: &str) -> (PathBuf, Folder) {
    let p = scratch(name);
    let f = Folder {
        path: p.to_string_lossy().into_owned(),
        ..Folder::default()
    };
    (p, f)
}

/// A look read in full, a long time after the folder was last changed.
fn look() -> Look {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    Look {
        read: true,
        now_ms: now + 30 * DAY,
        boot_ms: 0,
        idle_days: 7,
        user_id: fs::metadata(std::env::temp_dir()).unwrap().uid(),
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        protected: Some(vec![]),
        protected_entries: Some(vec![]),
        ..Look::default()
    }
}

fn why(v: &Verdict) -> &str {
    match v {
        Verdict::Keep(w) | Verdict::Remove(w) => w,
    }
}

fn folder_item(f: &Folder, o: OwnerAnswer, g: GitAnswer) -> Item {
    Item::Folder(f.clone(), o, g)
}

#[test]
fn an_unowned_idle_clean_folder_goes() {
    let (_p, f) = old_dir("goes");
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &look(),
    );
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    assert!(why(&v).contains("no owner is known"));
}

#[test]
fn an_owner_that_is_over_lets_a_young_folder_go() {
    let (_p, f) = old_dir("over");
    let mut l = look();
    l.now_ms -= 30 * DAY; // changed just now
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::Over { who: "s".into() }, GitAnswer::Clean),
        &l,
    );
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    assert!(why(&v).contains("its owner is gone"));
}

#[test]
fn a_live_owner_keeps_the_folder() {
    let (_p, f) = old_dir("alive");
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::Mine { who: "s".into() }, GitAnswer::Clean),
        &look(),
    );
    assert!(v.is_keep());
    assert!(why(&v).starts_with("its owner is alive"));
}

#[test]
fn an_unknown_owner_and_a_recent_change_keep_it_until_the_idle_days_pass() {
    let (_p, f) = old_dir("young");
    let mut l = look();
    l.now_ms -= 30 * DAY; // the folder changed just now
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::Unknown, GitAnswer::NotARepo),
        &l,
    );
    assert!(v.is_keep());
    assert!(why(&v).contains("changed since the last restart and within the idle days"));
    let item = folder_item(&f, OwnerAnswer::Unknown, GitAnswer::NotARepo);
    assert!(lifts_at(&item, &l).is_some());
}

#[test]
fn a_low_space_look_shortens_the_idle_days() {
    let (_p, f) = old_dir("low");
    let mut l = look();
    l.now_ms -= 30 * DAY - 2 * DAY; // changed two days ago
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert!(v.is_keep(), "{v:?}");
    l.low_space = true;
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
}

#[test]
fn a_process_inside_or_an_unread_list_keeps_it() {
    let (p, f) = old_dir("inuse");
    let item = folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo);
    let mut l = look();
    l.cwds = Some(vec![format!("{}/sub", p.display())]);
    assert!(why(&judge_with(&item, &l)).contains("a process is inside"));
    let mut l = look();
    l.cwds = None;
    assert!(why(&judge_with(&item, &l)).contains("could not be checked"));
    let mut l = look();
    l.open_paths = None;
    assert!(why(&judge_with(&item, &l)).contains("open files could not be checked"));
    let mut l = look();
    l.open_paths = Some(vec![format!("{}/a.txt", p.display())]);
    assert!(why(&judge_with(&item, &l)).contains("a file open inside"));
    let mut l = look();
    l.procs = Some(vec![ProcRef {
        pid: 9,
        ppid: 2,
        uid: 501,
        command: format!("tool {}", p.display()),
    }]);
    assert!(why(&judge_with(&item, &l)).contains("a live process names it"));
    let mut l = look();
    l.unreadable_may_be_in = true;
    assert!(why(&judge_with(&item, &l)).contains("could not be checked"));
}

#[test]
fn a_lock_held_inside_keeps_it_but_a_package_lockfile_does_not() {
    let (p, f) = old_dir("lock");
    let item = folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo);
    fs::write(p.join("yarn.lock"), "x").unwrap();
    // the files are new, so look from a later time: they are older than the idle days then
    let v = judge_with(&item, &look());
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    fs::write(p.join("SingletonLock"), "x").unwrap();
    assert!(why(&judge_with(&item, &look())).contains("a lock is held inside"));
}

#[test]
fn unsaved_work_keeps_it_and_an_unknown_git_answer_keeps_it() {
    let (_p, f) = old_dir("git");
    for (g, text) in [
        (GitAnswer::Dirty, "local changes"),
        (GitAnswer::Unpushed, "no remote"),
        (GitAnswer::Unknown, "could not be checked"),
    ] {
        let v = judge_with(&folder_item(&f, OwnerAnswer::NotMine, g), &look());
        assert!(v.is_keep(), "{g:?}");
        assert!(why(&v).contains(text), "{g:?}: {}", why(&v));
    }
}

#[test]
fn a_protected_entry_keeps_a_folder_or_a_process() {
    let (p, f) = old_dir("prot");
    let mut l = look();
    l.protected = Some(vec![p.to_string_lossy().into_owned()]);
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert!(why(&v).starts_with("it is protected"), "{v:?}");
    l.protected = None;
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert!(why(&v).contains("protected list cannot be read"));
}

#[test]
fn a_never_reached_folder_is_kept_first() {
    let (p, f) = old_dir("never");
    let mut l = look();
    l.never_reached = vec![(
        "Downloads".into(),
        p.parent().unwrap().to_string_lossy().into_owned(),
    )];
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert_eq!(why(&v), "no rule reaches Downloads");
}

#[test]
fn a_system_flag_a_link_and_an_app_name_keep_the_folder() {
    let (p, f) = old_dir("flags");
    let item = folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo);
    let mut l = look();
    l.system_flagged = vec![format!("{}/inner", p.display())];
    assert!(why(&judge_with(&item, &l)).contains("the system protects it"));
    let link = p.with_file_name(format!("{}-link", p.file_name().unwrap().to_string_lossy()));
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&p, &link).unwrap();
    let lf = Folder {
        path: link.to_string_lossy().into_owned(),
        ..Folder::default()
    };
    let v = judge_with(
        &folder_item(&lf, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &look(),
    );
    assert!(why(&v).contains("not a plain directory"), "{v:?}");
    let app = scratch("app").join("com.example.thing");
    fs::create_dir_all(&app).unwrap();
    let af = Folder {
        path: app.to_string_lossy().into_owned(),
        ..Folder::default()
    };
    let v = judge_with(
        &folder_item(&af, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &look(),
    );
    assert_eq!(why(&v), "an app's own name");
}

#[test]
fn an_unreadable_session_list_keeps_a_folder() {
    let (_p, f) = old_dir("noowners");
    let mut l = look();
    l.owners_readable = false;
    let v = judge_with(
        &folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &l,
    );
    assert!(why(&v).contains("session records unreadable"));
}

fn plook() -> Look {
    Look {
        user_id: 501,
        ..look()
    }
}

fn proc_item(pid: i32, uid: u32, o: OwnerAnswer) -> Item {
    Item::Process(
        Process {
            pid,
            uid,
            command: "runner".into(),
            ..Process::default()
        },
        o,
    )
}

#[test]
fn a_process_is_only_named_never_ended_and_a_live_parent_keeps_it() {
    let v = judge_with(
        &proc_item(500, 501, OwnerAnswer::Mine { who: "p".into() }),
        &plook(),
    );
    assert!(why(&v).starts_with("its owner is alive"), "{v:?}");
    let v = judge_with(
        &proc_item(500, 501, OwnerAnswer::Over { who: "p".into() }),
        &plook(),
    );
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    assert!(why(&v).contains("its owner is gone"));
    let v = judge_with(&proc_item(500, 501, OwnerAnswer::NotMine), &plook());
    assert_eq!(why(&v), "the process is no longer in the list");
    let v = judge_with(
        &proc_item(1, 501, OwnerAnswer::Over { who: "p".into() }),
        &plook(),
    );
    assert_eq!(why(&v), "a system process");
    let v = judge_with(
        &proc_item(500, 0, OwnerAnswer::Over { who: "p".into() }),
        &plook(),
    );
    assert_eq!(why(&v), "a process of another user");
    let mut l = plook();
    l.procs = None;
    let v = judge_with(
        &proc_item(500, 501, OwnerAnswer::Over { who: "p".into() }),
        &l,
    );
    assert!(why(&v).contains("the process list is unknown"));
}

#[test]
fn a_protected_name_in_the_command_keeps_the_process() {
    let mut l = plook();
    l.protected = Some(vec!["runner".into()]);
    let v = judge_with(
        &proc_item(500, 501, OwnerAnswer::Over { who: "p".into() }),
        &l,
    );
    assert!(why(&v).contains("protected"), "{v:?}");
}

#[test]
fn judge_without_a_look_fails_closed() {
    let (_p, f) = old_dir("nolook");
    let v = judge(&folder_item(&f, OwnerAnswer::NotMine, GitAnswer::NotARepo));
    assert!(v.is_keep());
    assert!(why(&v).contains("could not be read"));
}

fn cmd_item(pid: i32, ppid: i32, command: &str) -> Item {
    Item::Process(
        Process {
            pid,
            ppid,
            uid: plook().user_id,
            command: command.into(),
            ..Process::default()
        },
        OwnerAnswer::Over { who: "p".into() },
    )
}

#[test]
fn the_shipped_entries_keep_apps_sessions_and_the_engine() {
    use swarmjanitor::protected::default_entries;
    use swarmjanitor::types::ProcRef;
    let mut l = plook();
    l.protected_entries = Some(default_entries());
    l.home = "/Users/me".into();
    l.procs = Some(vec![
        ProcRef {
            pid: 900,
            ppid: 1,
            uid: l.user_id,
            command: "/usr/local/bin/claude --resume".into(),
        },
        ProcRef {
            pid: 901,
            ppid: 900,
            uid: l.user_id,
            command: "node build.js".into(),
        },
    ]);
    let keeps =
        |c: &str, pid, ppid, l: &Look| why(&judge_with(&cmd_item(pid, ppid, c), l)).to_string();
    // An app path with arguments (spaces in the path), but not a headless one.
    assert!(keeps(
        "/Applications/Notes Plus.app/Contents/MacOS/Notes Plus --x",
        500,
        1,
        &l
    )
    .contains("protected list: apps"));
    assert!(keeps("/Users/me/Applications/A.app/Contents/MacOS/A", 500, 1, &l).contains("apps"));
    assert!(!keeps(
        "/Applications/Chrome.app/Contents/MacOS/Chrome --headless=new",
        500,
        1,
        &l
    )
    .contains("protected list"));
    // The program or its first argument is claude; a process under it is protected too.
    assert!(keeps("node /opt/bin/claude --flag", 502, 1, &l).contains("open sessions"));
    assert!(keeps("node build.js", 501, 900, &l).contains("open sessions"));
    // The engine, by a path inside its command line.
    assert!(
        keeps("node /Users/me/Outcome Factory/engine/run.mjs", 503, 1, &l)
            .contains("Outcome Factory engine")
    );
    // An unread entry list keeps.
    l.protected_entries = None;
    assert!(keeps("runner", 504, 1, &l).contains("protected list cannot be read"));
}

#[test]
fn a_keep_names_the_question_that_gave_it() {
    let (p, f) = old_dir("asked");
    let ask = |o: OwnerAnswer, l: &Look| judge_asked(&folder_item(&f, o, GitAnswer::NotARepo), l);
    // 2: a live owner. 7: a recent change. 4: unsaved work. 5: protected. Remove: none.
    let (_, q) = ask(OwnerAnswer::Mine { who: "s".into() }, &look());
    assert_eq!(q, 2);
    let mut young = look();
    young.now_ms -= 30 * DAY;
    let (v, q) = ask(OwnerAnswer::Unknown, &young);
    assert!(v.is_keep());
    assert_eq!(q, 7);
    let item = folder_item(&f, OwnerAnswer::NotMine, GitAnswer::Dirty);
    let (v, q) = judge_asked(&item, &look());
    assert!(v.is_keep(), "{v:?}");
    assert_eq!(q, 4);
    let mut prot = look();
    prot.protected = Some(vec![p.to_string_lossy().into_owned()]);
    assert_eq!(ask(OwnerAnswer::NotMine, &prot).1, 5);
    let (v, q) = ask(OwnerAnswer::NotMine, &look());
    assert!(matches!(v, Verdict::Remove(_)));
    assert_eq!(q, 0);
}
