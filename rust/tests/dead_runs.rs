//! `dead-test-runs`: a run of an ended session goes while memory is hot; each state that cannot be read keeps it.

use std::collections::{HashMap, HashSet};

use swarmjanitor::owners::SessionMarks;
use swarmjanitor::rulejudge::{judge_process, Look};
use swarmjanitor::shapes::{find, FindCtx};
use swarmjanitor::types::{Process, Verdict};

const RULE: &str = "dead-test-runs";
const NOW: i64 = 1_800_000_000_000;

fn proc(pid: i32, ppid: i32, command: &str) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms: NOW - 3_600_000,
        command: command.to_string(),
        ..Process::default()
    }
}

fn procs() -> Vec<Process> {
    vec![
        proc(10, 1, "/bin/zsh -c eval 'node --test test/a.test.mjs'"),
        proc(11, 10, "node --test test/a.test.mjs"),
    ]
}

fn marks() -> HashMap<i32, SessionMarks> {
    [10, 11]
        .iter()
        .map(|p| {
            (
                *p,
                SessionMarks {
                    pid: Some(800),
                    session: Some("s-ended".into()),
                },
            )
        })
        .collect()
}

fn ctx() -> FindCtx {
    FindCtx {
        mem_hot: true,
        marks: Some(marks()),
        launchd_pids: Some(HashSet::new()),
        ..FindCtx::default()
    }
}

fn look() -> Look {
    Look {
        procs: Some(procs()),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: NOW,
        home: "/Users/test".into(),
        marks: Some(marks()),
        launchd_pids: Some(HashSet::new()),
        ..Look::default()
    }
}

fn pids(c: &FindCtx, list: &[Process]) -> Vec<i32> {
    find(RULE, list, c).iter().map(|p| p.pid).collect()
}

#[test]
fn a_run_of_an_ended_session_is_found_and_judged_for_removal() {
    assert_eq!(pids(&ctx(), &procs()), vec![11]);
    let p = &procs()[1];
    assert!(matches!(
        judge_process(RULE, p, &look()),
        Verdict::Remove(_)
    ));
}

#[test]
fn a_run_is_found_only_while_memory_is_hot() {
    let cool = FindCtx {
        mem_hot: false,
        ..ctx()
    };
    assert!(pids(&cool, &procs()).is_empty());
}

#[test]
fn unreadable_session_marks_keep_the_run() {
    let none = FindCtx {
        marks: None,
        ..ctx()
    };
    assert!(pids(&none, &procs()).is_empty());
    let l = Look {
        marks: None,
        ..look()
    };
    assert_eq!(
        judge_process(RULE, &procs()[1], &l),
        Verdict::keep("its session marks cannot be read")
    );
}

#[test]
fn unreadable_launchd_jobs_keep_the_run() {
    let none = FindCtx {
        launchd_pids: None,
        ..ctx()
    };
    assert!(pids(&none, &procs()).is_empty());
    let l = Look {
        launchd_pids: None,
        ..look()
    };
    assert!(judge_process(RULE, &procs()[1], &l).is_keep());
}

#[test]
fn no_process_list_keeps_the_run() {
    let l = Look {
        procs: None,
        ..look()
    };
    assert!(judge_process(RULE, &procs()[1], &l).is_keep());
}

#[test]
fn a_run_whose_session_process_still_runs_is_kept() {
    let mut list = procs();
    list.push(proc(800, 1, "/usr/local/bin/helper-session"));
    list[2].started_ms = NOW - 7_200_000;
    assert!(pids(&ctx(), &list).is_empty());
    let l = Look {
        procs: Some(list.clone()),
        ..look()
    };
    assert!(judge_process(RULE, &list[1], &l).is_keep());
}

#[test]
fn a_run_with_a_missing_mark_or_a_job_on_top_is_kept() {
    let mut m = marks();
    m.get_mut(&10).unwrap().session = None;
    let c = FindCtx {
        marks: Some(m),
        ..ctx()
    };
    assert!(pids(&c, &procs()).is_empty());
    let c = FindCtx {
        launchd_pids: Some([10].into_iter().collect()),
        ..ctx()
    };
    assert!(pids(&c, &procs()).is_empty());
}

#[test]
fn a_run_under_a_program_that_is_no_shell_is_kept() {
    let mut list = procs();
    list[0].command = "/usr/local/bin/some-tool run".into();
    assert!(pids(&ctx(), &list).is_empty());
}
