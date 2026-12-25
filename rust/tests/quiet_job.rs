//! The quiet-headless-job rule on the Rust judge: the same questions as `src/rules/quiet-headless-job.mjs`, and each
//! state that cannot be read is a keep.

use std::collections::HashMap;
use std::fs;

use swarmjanitor::rulejudge::{judge_process, HeadlessJob, Look};
use swarmjanitor::owners::board::Board;
use swarmjanitor::owners::headless;
use swarmjanitor::shapes::{find, FindCtx, PORTED};
use swarmjanitor::types::{Process, Verdict};

const RULE: &str = "quiet-headless-job";
const MIN: i64 = 60_000;

fn job() -> Process {
    Process {
        pid: 700,
        ppid: 1,
        uid: 501,
        started_ms: 0,
        command: "/usr/local/bin/node /jobs/agent.js".into(),
        ..Process::default()
    }
}

fn board() -> Board {
    Board {
        worktrees: "/work/wt".into(),
        work: None,
        runs: vec![("T-1-9".into(), "running".into())],
        tickets: Vec::new(),
    }
}

fn look(quiet_min: i64, cwd: Option<&str>, boards: Vec<Board>) -> Look {
    Look {
        procs: Some(vec![job()]),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: 500 * MIN,
        home: "/Users/test".into(),
        headless: HashMap::from([(
            700,
            HeadlessJob {
                cwd: cwd.map(str::to_string),
                quiet_ms: quiet_min * MIN,
            },
        )]),
        boards,
        ..Look::default()
    }
}

#[test]
fn the_rule_is_ported_and_finds_only_the_jobs_the_session_files_name() {
    assert!(PORTED.contains(&RULE));
    let other = Process { pid: 9, ..job() };
    let ctx = FindCtx {
        headless_pids: vec![700],
        ..FindCtx::default()
    };
    let found = find(RULE, &[job(), other], &ctx);
    assert_eq!(found.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![700]);
}

#[test]
fn a_quiet_job_with_no_live_board_run_goes() {
    let l = look(31, Some("/elsewhere/x"), vec![board()]);
    assert!(matches!(
        judge_process(RULE, &job(), &l),
        Verdict::Remove(_)
    ));
}

#[test]
fn a_job_that_wrote_lately_stays() {
    let l = look(29, Some("/elsewhere/x"), vec![board()]);
    assert_eq!(
        judge_process(RULE, &job(), &l),
        Verdict::keep("it wrote output within 30 minutes")
    );
}

#[test]
fn no_board_no_folder_or_a_live_board_run_is_a_keep() {
    assert_eq!(
        judge_process(RULE, &job(), &look(99, Some("/x"), vec![])),
        Verdict::keep("no board is set, so a live board run cannot be ruled out")
    );
    assert_eq!(
        judge_process(RULE, &job(), &look(99, None, vec![board()])),
        Verdict::keep("its working folder is unknown")
    );
    let live = look(99, Some("/work/wt/T-1-9"), vec![board()]);
    assert_eq!(
        judge_process(RULE, &job(), &live),
        Verdict::keep("its board run is live")
    );
}

#[test]
fn unreadable_session_records_a_missing_job_and_no_process_list_are_keeps() {
    let unreadable = Look {
        sessions_readable: false,
        ..look(99, Some("/x"), vec![board()])
    };
    assert!(judge_process(RULE, &job(), &unreadable).is_keep());
    let unknown = Look {
        headless: HashMap::new(),
        ..look(99, Some("/x"), vec![board()])
    };
    assert!(judge_process(RULE, &job(), &unknown).is_keep());
    let nolist = Look {
        procs: None,
        ..look(99, Some("/x"), vec![board()])
    };
    assert!(judge_process(RULE, &job(), &nolist).is_keep());
}

#[test]
fn the_reader_takes_only_headless_sessions_and_measures_the_quiet_from_the_transcript() {
    let dir = std::env::temp_dir().join(format!("sj-quiet-{}", std::process::id()));
    let sessions = dir.join("sessions");
    let history = dir.join("history");
    fs::create_dir_all(&sessions).unwrap();
    let rec = |pid: i32, entry: &str| {
        format!(r#"{{"pid":{pid},"sessionId":"s{pid}","entrypoint":"{entry}","cwd":"/a/b"}}"#)
    };
    fs::write(sessions.join("1.json"), rec(1, "sdk-cli")).unwrap();
    fs::write(sessions.join("2.json"), rec(2, "cli")).unwrap();
    fs::write(sessions.join("3.json"), "not json").unwrap();
    let jobs = headless::jobs(sessions.to_str().unwrap()).unwrap();
    assert_eq!(jobs.keys().copied().collect::<Vec<_>>(), vec![1]);
    // No transcript: quiet since the start. A transcript written now: quiet for nothing.
    let h = history.to_str().unwrap();
    assert_eq!(
        headless::quiet_ms(h, "s1", Some("/a/b"), 1_000, 61_000),
        60_000
    );
    let folder = history.join("-a-b");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("s1.jsonl"), "x").unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!(headless::quiet_ms(h, "s1", Some("/a/b"), 1_000, now) < 5_000);
    assert!(headless::jobs(dir.join("missing").to_str().unwrap())
        .unwrap()
        .is_empty());
    fs::remove_dir_all(&dir).unwrap();
}
