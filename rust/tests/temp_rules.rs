//! The three temp-folder rules (temp-entries, private-tmp-folders, listed-run-folders): the shared lister, the walk of an
//! entry and the checks of the judge's temp kind, ported from `src/temp-rules.mjs` and `src/judge.mjs`.

use std::fs;
use std::os::unix::fs::MetadataExt;

use swarmjanitor::foldrules::FOLDER_PORTED;
use swarmjanitor::judge::Look;
use swarmjanitor::rulejudge::not_ported;
use swarmjanitor::temprules::{
    is_shared_temp_root, is_user_temp_root, judge_temp_entry, list_entries, prefix_list, run_roots,
    walk_entry, window, ListSpec, TempAge, TempEntry, TempWalk,
};
use swarmjanitor::types::{GitAnswer, ProcRef, Verdict};

fn uid_of(p: &std::path::Path) -> u32 {
    fs::metadata(p).unwrap().uid()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sj-temp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn look() -> Look {
    Look {
        read: true,
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    }
}

fn entry(root: &str, name: &str, listed: bool) -> TempEntry {
    TempEntry {
        path: format!("{root}/{name}"),
        name: name.into(),
        listed,
        root_forms: vec![root.into()],
    }
}

fn free() -> TempWalk {
    TempWalk::Free {
        is_dir: true,
        has_git: false,
    }
}

#[test]
fn the_three_rules_are_no_longer_named_as_not_ported() {
    for n in ["temp-entries", "private-tmp-folders", "listed-run-folders"] {
        assert!(FOLDER_PORTED.contains(&n), "{n}");
        assert!(!not_ported().contains(&n), "{n}");
    }
}

#[test]
fn the_roots_have_the_shapes_the_platform_names() {
    assert!(is_user_temp_root("/private/var/folders/ab/xyz_123/T"));
    assert!(!is_user_temp_root("/private/var/folders/abc/xyz/T"));
    assert!(!is_user_temp_root("/private/var/folders/ab/xyz/T/x"));
    assert!(is_shared_temp_root("/private/tmp"));
    assert!(!is_shared_temp_root("/private/tmp/x"));
}

#[test]
fn prefixes_drop_empty_names_and_names_that_leave_the_folder() {
    assert_eq!(
        prefix_list("a-:b/c::d_"),
        vec!["a-".to_string(), "d_".into()]
    );
    assert!(prefix_list("").is_empty());
}

#[test]
fn a_run_root_is_at_least_two_levels_below_home() {
    let got = run_roots(
        "/h/me:/h/me/a:/h/me/a/b:/elsewhere/x/y:rel/x/y:/h/me/../me/c/d",
        "/h/me",
    );
    assert_eq!(got, vec!["/h/me/a/b".to_string(), "/h/me/../me/c/d".into()]);
}

#[test]
fn the_window_takes_a_slice_and_the_next_pass_goes_on_where_it_ended() {
    let names: Vec<String> = (0..5).map(|i| format!("n{i}")).collect();
    let mut next = 0;
    assert_eq!(window(names.clone(), 2, &mut next), vec!["n0", "n1"]);
    assert_eq!(window(names.clone(), 2, &mut next), vec!["n2", "n3"]);
    assert_eq!(window(names.clone(), 2, &mut next), vec!["n4", "n0"]);
    assert_eq!(
        window(names.clone(), 9, &mut next),
        names,
        "a small folder is taken whole"
    );
}

#[test]
fn the_lister_takes_listed_names_first_and_leaves_skipped_files_and_unlisted_ones_out() {
    let root = scratch("list");
    for d in ["keep-1", "tmp-b", "tmp-a", "other", "skipme"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    fs::write(root.join("tmp-file"), b"x").unwrap();
    let r = root.to_string_lossy().to_string();
    let uid = uid_of(&root);
    let prefixes = prefix_list("tmp-");
    let skip = vec![format!("{r}/skipme/inner")];
    let spec = |unlisted, folders, own_uid| ListSpec {
        root: &r,
        root_ok: &|_| true,
        own: true,
        uid: own_uid,
        prefixes: &prefixes,
        unlisted,
        folders,
        skip: &skip,
    };
    let names = |v: Vec<TempEntry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
    let got = list_entries(&spec(true, true, uid), &mut |n| n);
    assert_eq!(names(got), vec!["tmp-a", "tmp-b", "keep-1", "other"]);
    let only_listed = list_entries(&spec(false, false, uid), &mut |n| n);
    assert_eq!(names(only_listed), vec!["tmp-a", "tmp-b", "tmp-file"]);
    assert!(
        list_entries(&spec(true, true, uid + 1), &mut |n| n).is_empty(),
        "a folder of another user"
    );
    let none = ListSpec {
        prefixes: &[],
        unlisted: false,
        ..spec(false, false, uid)
    };
    assert!(
        list_entries(&none, &mut |n| n).is_empty(),
        "nothing listed, nothing taken"
    );
    let wrong = ListSpec {
        root_ok: &|_| false,
        ..spec(true, false, uid)
    };
    assert!(
        list_entries(&wrong, &mut |n| n).is_empty(),
        "a root of the wrong shape"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_walk_keeps_a_young_entry_and_frees_an_old_one_and_sees_git() {
    let root = scratch("walk");
    fs::create_dir_all(root.join("a/.git")).unwrap();
    fs::write(root.join("a/f"), b"x").unwrap();
    let p = root.join("a").to_string_lossy().to_string();
    let uid = uid_of(&root);
    assert_eq!(
        walk_entry(&p, 0, uid, &[]),
        TempWalk::Keep("changed too recently".into())
    );
    assert_eq!(
        walk_entry(&p, i64::MAX, uid, &[]),
        TempWalk::Free {
            is_dir: true,
            has_git: true
        }
    );
    assert!(
        matches!(walk_entry(&p, i64::MAX, uid + 1, &[]), TempWalk::Keep(w) if w == "owned by another user")
    );
    assert!(
        matches!(walk_entry(&p, i64::MAX, uid, std::slice::from_ref(&p)), TempWalk::Keep(w) if w.contains("system protects"))
    );
    let _ = fs::remove_dir_all(&root);
}

fn why(v: &Verdict) -> String {
    match v {
        Verdict::Keep(w) | Verdict::Remove(w) => w.clone(),
        #[allow(unreachable_patterns)]
        _ => String::new(),
    }
}

#[test]
fn a_clean_old_unused_entry_goes_and_each_unread_state_keeps_it() {
    let e = entry("/t", "run-1", false);
    let go = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &free(),
        false,
        GitAnswer::Clean,
        &look(),
    );
    assert!(
        matches!(&go, Verdict::Remove(w) if w.starts_with("rule temp-entries:")),
        "{go:?}"
    );
    let unread = Look {
        read: false,
        ..look()
    };
    let no_open = Look {
        open_paths: None,
        ..look()
    };
    let no_procs = Look {
        procs: None,
        ..look()
    };
    for (l, word) in [
        (unread, "could not be read"),
        (no_open, "open files"),
        (no_procs, "processes"),
    ] {
        let v = judge_temp_entry(
            "temp-entries",
            &e,
            &TempAge::Idle,
            &free(),
            false,
            GitAnswer::Clean,
            &l,
        );
        assert!(v.is_keep() && why(&v).contains(word), "{v:?}");
    }
}

#[test]
fn the_kind_keeps_an_app_name_unless_the_person_listed_it_and_an_owner_or_walk_keep() {
    let app = entry("/t", "com.example.cache", false);
    let v = judge_temp_entry(
        "temp-entries",
        &app,
        &TempAge::Idle,
        &free(),
        false,
        GitAnswer::Clean,
        &look(),
    );
    assert_eq!(why(&v), "an app's own name");
    let listed = entry("/t", "com.example.cache", true);
    assert!(matches!(
        judge_temp_entry(
            "temp-entries",
            &listed,
            &TempAge::Over,
            &free(),
            false,
            GitAnswer::Clean,
            &look()
        ),
        Verdict::Remove(_)
    ));
    let alive = TempAge::Keep("its owner is alive: a session".into());
    let v = judge_temp_entry(
        "temp-entries",
        &entry("/t", "x", false),
        &alive,
        &free(),
        false,
        GitAnswer::Clean,
        &look(),
    );
    assert_eq!(why(&v), "its owner is alive: a session");
    let young = TempWalk::Keep("changed too recently".into());
    let v = judge_temp_entry(
        "temp-entries",
        &entry("/t", "x", false),
        &TempAge::Idle,
        &young,
        false,
        GitAnswer::Clean,
        &look(),
    );
    assert_eq!(why(&v), "changed too recently");
}

#[test]
fn an_open_file_a_naming_process_a_live_child_and_unsaved_git_work_each_keep_it() {
    let e = entry("/t", "run-1", false);
    let held = Look {
        open_paths: Some(vec!["/t/run-1/deep/f".into()]),
        ..look()
    };
    let v = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &free(),
        false,
        GitAnswer::Clean,
        &held,
    );
    assert_eq!(why(&v), "a process has it open or works inside");
    let other = Look {
        open_paths: Some(vec!["/t/run-10/f".into()]),
        ..look()
    };
    let v = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &free(),
        false,
        GitAnswer::Clean,
        &other,
    );
    assert!(
        matches!(v, Verdict::Remove(_)),
        "a sibling with a longer name is no file inside it: {v:?}"
    );
    let named = Look {
        procs: Some(vec![ProcRef {
            pid: 9,
            ppid: 1,
            uid: 1,
            command: "node /t/run-1/x.js".into(),
            started_ms: 0,
        }]),
        ..look()
    };
    let v = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &free(),
        false,
        GitAnswer::Clean,
        &named,
    );
    assert_eq!(why(&v), "a live process names it");
    let v = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &free(),
        true,
        GitAnswer::Clean,
        &look(),
    );
    assert_eq!(why(&v), "holds the folder of a running process");
    let git = TempWalk::Free {
        is_dir: true,
        has_git: true,
    };
    for (g, word) in [
        (GitAnswer::Unknown, "could not be checked"),
        (GitAnswer::Dirty, "local changes"),
        (GitAnswer::Unpushed, "no remote"),
    ] {
        let v = judge_temp_entry("temp-entries", &e, &TempAge::Idle, &git, false, g, &look());
        assert!(v.is_keep() && why(&v).contains(word), "{v:?}");
    }
    let v = judge_temp_entry(
        "temp-entries",
        &e,
        &TempAge::Idle,
        &git,
        false,
        GitAnswer::Clean,
        &look(),
    );
    assert!(matches!(v, Verdict::Remove(_)));
}
