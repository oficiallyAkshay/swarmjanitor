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
        look: None,
        owns_cache: false,
        judge: Some(&mut judging),
        transcripts: None,
        look_rules: None,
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
    fn ask_process(&mut self, p: &swarmjanitor::types::Process) -> Verdict {
        self.0.push(format!("pid {}", p.pid));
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
        look: None,
        owns_cache: false,
        judge: Some(&mut fake),
        transcripts: None,
        look_rules: None,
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
fn a_named_owner_command_that_says_no_keeps_the_folder_for_its_owner() {
    let (mut taken, h) = look_with(
        "cmd",
        Some(r#"{"ownerCommands":[["/bin/sh","-c","echo no"]]}"#),
        None,
    );
    assert!(taken.look.owners_readable);
    let v = judge_folder(&mut taken, h.join("w").to_str().unwrap());
    assert!(
        matches!(&v, Verdict::Keep(w) if w.contains("its owner is alive")),
        "{v:?}"
    );
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn a_named_owner_command_that_says_not_mine_leaves_the_owner_unknown() {
    let (mut taken, h) = look_with(
        "cmd2",
        Some(r#"{"ownerCommands":[["/bin/sh","-c","echo 'not mine'"]]}"#),
        None,
    );
    assert!(taken.look.owners_readable);
    let v = judge_folder(&mut taken, h.join("w").to_str().unwrap());
    assert!(
        !matches!(&v, Verdict::Keep(w) if w.contains("its owner is alive")),
        "{v:?}"
    );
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
fn a_process_of_an_open_session_is_kept_for_its_owner() {
    use swarmjanitor::lookread::judge_process;
    use swarmjanitor::types::Process;
    let h = home("proc");
    let paths = SessionPaths::under(h.to_str().unwrap());
    let work = h.join("work/p");
    fs::create_dir_all(&work).unwrap();
    record(&paths, "s9", work.to_str().unwrap(), false);
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    // A Linux run cannot read processes, so the list is made known and empty.
    taken.look.procs = Some(Vec::new());
    let p = Process {
        pid: 4242,
        uid: 0,
        // The desktop reader matches a path exactly, so the program path is the session's own folder.
        command: work.to_str().unwrap().to_string(),
        ..Process::default()
    };
    let v = judge_process(&mut taken, &p);
    assert!(
        matches!(&v, Verdict::Keep(w) if w.contains("its owner is alive")),
        "{v:?}"
    );
    let _ = fs::remove_dir_all(&h);
}

#[test]
fn the_process_job_judges_each_candidate_with_the_judge_of_the_walk() {
    use swarmjanitor::run::{run_jobs, ProcessJob};
    use swarmjanitor::types::Process;
    let (mut hot, mut rest, mut level) = (|| false, || (), || None);
    let mut fake = Fake(Vec::new());
    let mut read = || {
        vec![
            Process {
                pid: 7,
                ..Process::default()
            },
            Process {
                pid: 8,
                ..Process::default()
            },
        ]
    };
    let job = WalkJob {
        roots: Vec::new(),
        every_turns: 1,
        cache_file: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: Some(&mut fake),
        transcripts: None,
    };
    let procs = ProcessJob {
        every_turns: 1,
        read: &mut read,
    };
    let mut log = Log::new(Vec::new());
    run_jobs(
        &mut log,
        Some(1),
        Duration::ZERO,
        Some(job),
        Some(procs),
        None,
        None,
    );
    let text = String::from_utf8(log.into_inner()).unwrap();
    assert!(
        text.contains("\"judged\":2") && text.contains("\"wouldRemove\":2"),
        "{text}"
    );
    assert!(fake.0.contains(&"pid 7".to_string()) && fake.0.contains(&"pid 8".to_string()));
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

/// A judge with a look print of its own: it records what the loop asks of it.
struct Printed(Vec<String>);
impl Judge for Printed {
    fn begin(&mut self) {
        self.0.push("begin".into());
    }
    fn ask(&mut self, path: &str) -> Verdict {
        self.0.push(path.to_string());
        Verdict::keep("test")
    }
    fn ask_process(&mut self, _p: &swarmjanitor::types::Process) -> Verdict {
        Verdict::keep("test")
    }
    fn look_print(&mut self) -> Option<String> {
        self.0.push("print".into());
        Some("print-one".into())
    }
}

fn walk_with_keep(tag: &str, under: &str, mut judge: Printed) -> (String, Vec<String>) {
    use swarmjanitor::cache::Hit;
    use swarmjanitor::cachefile::{write_cache, Cache};
    use swarmjanitor::json::Json;
    let root = home(tag);
    fs::create_dir_all(root.join("g/.git")).unwrap();
    let cache_file = root.join("cache.json");
    let mut cache = Cache::default();
    cache.head.push((
        "keeps".into(),
        Json::Arr(vec![Json::Obj(vec![
            ("look".into(), Json::Str(under.into())),
            ("verdict".into(), Json::Str("keep".into())),
        ])]),
    ));
    cache
        .verdicts
        .put(root.join("g").to_str().unwrap(), Hit::Look(0));
    write_cache(&cache_file, &cache).unwrap();
    let (mut hot, mut rest, mut level) = (|| false, || (), || None);
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: Some(cache_file),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: None,
        owns_cache: false,
        judge: Some(&mut judge),
        transcripts: None,
        look_rules: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let out = String::from_utf8(log.into_inner()).unwrap();
    let _ = fs::remove_dir_all(&root);
    (out, judge.0)
}

#[test]
fn a_look_keep_under_the_loops_own_look_answers_and_the_folder_is_not_asked() {
    let (out, calls) = walk_with_keep("lk-same", "print-one", Printed(Vec::new()));
    assert!(
        out.contains("\"cached\":1") && out.contains("\"checked\":0"),
        "{out}"
    );
    assert_eq!(calls, vec!["print"], "no folder is asked");
}

#[test]
fn a_look_keep_under_another_look_is_asked_again_with_the_look_already_taken() {
    let (out, calls) = walk_with_keep("lk-other", "print-two", Printed(Vec::new()));
    assert!(
        out.contains("\"checked\":1") && out.contains("\"cached\":0"),
        "{out}"
    );
    assert_eq!(calls.first().map(String::as_str), Some("print"));
    assert_eq!(calls.len(), 3, "{calls:?}");
}
