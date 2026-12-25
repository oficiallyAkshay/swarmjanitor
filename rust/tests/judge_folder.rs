//! `judge_folder` with a real owner read from made-up session folders, and the loop that calls it for the folders the
//! slow pass asks about. A Linux run cannot read processes (the kernel readers are for a Mac), so no folder reaches a
//! `Remove` here: the tests show the owner answer, the unreadable-records answer and the loop's counts.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use swarmjanitor::log::Log;
use swarmjanitor::lookread::{judge_folder, take_look, Judging, Kept, SessionPaths};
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
    let mut judging = Judging::new(SessionPaths::under(state.to_str().unwrap()), None, 0);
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
