//! The owner readers against real processes on a Mac: a started sleeper with a known environment, a reused pid and
//! a process of another user. These start a program, so they live here and not in `src/`, which the no-harm scan
//! keeps free of any start of a program.

#![cfg(target_os = "macos")]

use std::process::{Child, Command};
use swarmjanitor::owners::{launchd_jobs, session_marks, JobAnswer};
use swarmjanitor::readings::{process, processes};

fn sleeper(vars: &[(&str, &str)]) -> Child {
    let mut c = Command::new("/bin/sleep");
    c.arg("3").env_clear();
    for (k, v) in vars {
        c.env(k, v);
    }
    c.spawn().unwrap()
}

#[test]
fn the_environment_of_a_started_process_is_read() {
    let mut a = sleeper(&[
        ("CLAUDE_PID", "4321"),
        ("CLAUDE_CODE_SESSION_ID", "sess-1"),
        ("XPC_SERVICE_NAME", "com.example.job"),
    ]);
    let mut b = sleeper(&[("XPC_SERVICE_NAME", "0")]);
    let (pa, pb) = (a.id() as i32, b.id() as i32);
    let list = [process(pa).unwrap(), process(pb).unwrap()];
    let marks = session_marks(&list, &[pa, pb]);
    let jobs = launchd_jobs(&list, &[pa, pb]);
    a.wait().unwrap();
    b.wait().unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[&pa].pid, Some(4321));
    assert_eq!(marks[&pa].session.as_deref(), Some("sess-1"));
    assert_eq!(
        jobs[&pa],
        JobAnswer::Job {
            label: "com.example.job".into()
        }
    );
    assert_eq!(jobs[&pb], JobAnswer::NotJob);
}

#[test]
fn a_reused_pid_is_not_given_another_process_marks() {
    let mut a = sleeper(&[("CLAUDE_PID", "4321")]);
    let pa = a.id() as i32;
    let mut stale = process(pa).unwrap();
    stale.started_ms -= 60_000;
    let marks = session_marks(&[stale], &[pa]);
    a.wait().unwrap();
    assert!(marks.is_empty());
}

#[test]
fn another_users_process_has_no_answer() {
    let init = processes().into_iter().find(|p| p.pid == 1).unwrap();
    assert!(session_marks(std::slice::from_ref(&init), &[1]).is_empty());
    assert_eq!(launchd_jobs(&[init], &[1])[&1], JobAnswer::Unknown);
}
