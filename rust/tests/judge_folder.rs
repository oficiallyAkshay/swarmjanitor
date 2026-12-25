//! `judge_folder` with a real owner read from made-up session folders, and the loop that calls it for the folders the
//! slow pass asks about. A Linux run cannot read processes (the kernel readers are for a Mac), so no folder reaches a
//! `Remove` here: the tests show the owner answer, the unreadable-records answer and the loop's counts.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use swarmjanitor::log::Log;
use swarmjanitor::lookconf::{read_conf, LookConf};
use swarmjanitor::lookread::{
    judge_folder, take_look, take_look_with, Judging, Kept, SessionPaths, Taken,
};
use swarmjanitor::run::{run_with, Judge, WalkJob};
use swarmjanitor::types::Verdict;

fn home(tag: &str) -> PathBuf {
    let h = std::env::temp_dir().join(format!("sj-jf-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&h);
    fs::create_dir_all(&h).unwrap();
    h
}

fn record(paths: &SessionPaths, name: &str, cwd: &str, archived: bool) {
    let dir = format!("{}/acct/org", paths.sessions_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        format!("{dir}/{name}.json"),
        format!("{{\"sessionId\":\"{name}\",\"cwd\":\"{cwd}\",\"isArchived\":{archived}}}"),
    )
    .unwrap();
}

fn text(v: &Verdict) -> &str {
    match v {
        Verdict::Keep(w) | Verdict::Remove(w) => w,
    }
}

#[test]
fn a_folder_of_an_open_session_is_kept_for_its_owner() {
    let h = home("live");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let work = h.join("work/a");
    fs::create_dir_all(&work).unwrap();
    record(&paths, "s1", work.to_str().unwrap(), false);
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    assert!(taken.look.owners_readable);
    let v = judge_folder(&mut taken, work.to_str().unwrap());
    assert!(
        matches!(&v, Verdict::Keep(w) if w.contains("its owner is alive")),
        "{v:?}"
    );
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn an_archived_session_no_longer_keeps_its_folder_for_its_owner() {
    let h = home("over");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let work = h.join("work/b");
    fs::create_dir_all(&work).unwrap();
    record(&paths, "s2", work.to_str().unwrap(), true);
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    let v = judge_folder(&mut taken, work.to_str().unwrap());
    // The owner is over, so the keep comes from a later question (here the unread process list), never the owner.
    assert!(v.is_keep());
    assert!(!text(&v).contains("its owner is alive"), "{v:?}");
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn an_unreadable_session_record_keeps_every_folder() {
    let h = home("bad");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let dir = format!("{}/acct", paths.sessions_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(format!("{dir}/x.json"), "not json").unwrap();
    let work = h.join("work/c");
    fs::create_dir_all(&work).unwrap();
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    assert!(!taken.look.owners_readable);
    let v = judge_folder(&mut taken, work.to_str().unwrap());
    assert!(text(&v).contains("session records unreadable"), "{v:?}");
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn the_loop_judges_each_folder_the_cache_did_not_answer_and_logs_the_counts() {
    let root = home("loop-tree");
    for g in 0..3 {
        fs::create_dir_all(root.join(format!("g{g}/.git"))).unwrap();
    }
    let state = home("loop-state");
    let mut judging = Judging::new(SessionPaths::under(state.to_str().unwrap()), None, 0, None);
    let (mut hot, mut rest, mut level) = (|| false, || (), || None);
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: Some(&mut judging),
        transcripts: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let out = String::from_utf8(log.into_inner()).unwrap();
    let walk = out.lines().find(|l| l.contains("\"walk\"")).unwrap();
    assert!(walk.contains("\"checked\":3"), "{walk}");
    assert!(
        walk.contains("\"judged\":3") && walk.contains("\"keptByJudge\":3"),
        "{walk}"
    );
    assert!(walk.contains("\"wouldRemove\":0"), "{walk}");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

struct Fake(Vec<String>);
impl Judge for Fake {
    fn begin(&mut self) {
        self.0.push("begin".into());
    }
    fn ask(&mut self, path: &str) -> Verdict {
        self.0.push(path.to_string());
        Verdict::Remove("test".into())
    }
}

#[test]
fn a_walk_with_nothing_asked_takes_no_look_and_a_remove_is_only_counted() {
    let root = home("fake");
    fs::create_dir_all(root.join("g/.git")).unwrap();
    let mut fake = Fake(Vec::new());
    let (mut hot, mut rest, mut level) = (|| false, || (), || None);
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: Some(&mut fake),
        transcripts: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let out = String::from_utf8(log.into_inner()).unwrap();
    assert_eq!(fake.0.len(), 2, "{:?}", fake.0);
    assert!(out.contains("\"wouldRemove\":1"), "{out}");
    assert!(root.join("g").exists(), "nothing is removed");
    let _ = fs::remove_dir_all(&root);
}

fn look_with(tag: &str, settings: Option<&str>, rules: Option<&str>) -> (Taken, PathBuf) {
    let h = home(tag);
    let paths = SessionPaths::under(h.to_str().unwrap());
    let dir = h.join("settings");
    fs::create_dir_all(&dir).unwrap();
    if let Some(t) = settings {
        fs::write(dir.join("settings.json"), t).unwrap();
    }
    if let Some(t) = rules {
        fs::write(dir.join("rules.json"), t).unwrap();
    }
    let conf = read_conf(&dir);
    let taken = take_look_with(&paths, &mut Kept::default(), 0, 0, 0, None, &conf);
    (taken, h)
}

#[test]
fn a_named_owner_command_is_never_run_and_keeps_every_folder() {
    let (mut taken, h) = look_with("cmd", Some(r#"{"ownerCommands":[["/bin/true"]]}"#), None);
    assert!(!taken.look.owners_readable);
    let v = judge_folder(&mut taken, h.join("w").to_str().unwrap());
    assert!(text(&v).contains("session records unreadable"), "{v:?}");
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn a_board_whose_records_cannot_be_read_keeps_every_folder() {
    let (taken, h) = look_with(
        "board",
        Some(r#"{"boards":[{"db":"/no/such/board.db","worktrees":"/no/wt"}]}"#),
        None,
    );
    assert!(!taken.look.owners_readable);
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn the_users_protected_apps_reach_the_look_and_a_bad_rules_file_leaves_it_unread() {
    let (taken, h) = look_with("prot", None, Some(r#"{"protected":["Notes"]}"#));
    assert_eq!(taken.look.protected, Some(vec!["Notes".to_string()]));
    let _ = fs::remove_dir_all(&h);
    let (mut taken, h) = look_with("badrules", None, Some("{nope"));
    assert_eq!(taken.look.protected, None);
    let v = judge_folder(&mut taken, h.join("w").to_str().unwrap());
    assert!(v.is_keep());
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn no_settings_make_the_plain_look_of_before() {
    let h = home("plain");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let a = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    let conf = LookConf {
        protected: Some(vec![]),
        ..LookConf::default()
    };
    let b = take_look_with(&paths, &mut Kept::default(), 0, 0, 0, None, &conf);
    assert_eq!(a.look.protected, b.look.protected);
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn a_look_of_the_loop_asks_the_loops_own_transcript_reader() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use swarmjanitor::owners::transcripts::Transcripts;
    let state = home("shared-tr");
    let paths = SessionPaths::under(state.to_str().unwrap());
    fs::create_dir_all(&paths.history_dir).unwrap();
    record(&paths, "s1", "/nowhere/a", false);
    let shared = Rc::new(RefCell::new(Transcripts::new(&paths.history_dir, None)));
    let mut judging = Judging::new(paths, None, 0, None).with_transcripts(shared.clone());
    assert_eq!(
        Rc::strong_count(&shared),
        2,
        "the judge holds it, not a copy"
    );
    judging.begin();
    assert!(
        Rc::strong_count(&shared) > 2,
        "the session readers of the look hold the loop's reader"
    );
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn two_times_sharing_a_hash_skip_a_reopen_but_a_folder_in_use_is_still_kept() {
    use std::collections::HashMap;
    use std::time::UNIX_EPOCH;
    use swarmjanitor::walk::{path_hash, root_hash, time_hash, Pacer, Walker};

    let h = home("hash");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let root = h.join("tree");
    let work = root.join("work");
    fs::create_dir_all(&work).unwrap();
    record(&paths, "s3", work.to_str().unwrap(), false);
    let r = root.to_str().unwrap().to_string();
    let place = path_hash(root_hash(&r), b"work");
    // Two different times (nanoseconds apart) that fold to the same 32 bits at this folder's place.
    let mut seen: HashMap<u32, i64> = HashMap::new();
    let (a, b) = (1_700_000_000_000_000_000_i64..)
        .find_map(|t| seen.insert(time_hash(place, t), t).map(|first| (first, t)))
        .unwrap();
    assert_ne!(a, b);
    // Time stands for the same place only: the same time at another place gives another hash.
    assert_ne!(
        time_hash(place, a),
        time_hash(path_hash(root_hash(&r), b"other"), a)
    );
    let set = |ns: i64| {
        let t = UNIX_EPOCH + Duration::from_nanos(ns as u64);
        fs::File::open(&work).unwrap().set_modified(t).unwrap();
    };
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    set(a);
    w.pass(&r, &mut pacer);
    set(b);
    // The root's own time did not change, and the hash of the folder's new time matches: the walk opens nothing.
    let p = w.pass(&r, &mut pacer);
    assert_eq!((p.opened, p.changed_count), (0, 0));
    // The match proves nothing about use: the judge reads the folder fresh and its owner is alive, so it is kept.
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    let v = judge_folder(&mut taken, work.to_str().unwrap());
    assert!(
        matches!(&v, Verdict::Keep(w) if w.contains("its owner is alive")),
        "{v:?}"
    );
    let _ = fs::remove_dir_all(&h);
}
