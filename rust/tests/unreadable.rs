//! Each state the judge cannot read is a keep, never a guess: git fails, no process list, no session records,
//! an owner no reader could name, a user that cannot be read.

use swarmjanitor::judge::judge;
use swarmjanitor::rulejudge::{judge_folder, judge_process, Look};
use swarmjanitor::types::*;

fn orphan() -> Process {
    Process {
        pid: 50,
        ppid: 1,
        uid: 501,
        started_ms: 0,
        command: "/usr/local/bin/node --test a.test.mjs".into(),
        ..Process::default()
    }
}

fn readable() -> Look {
    Look {
        procs: Some(vec![orphan()]),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: 10_000_000,
        home: "/Users/test".into(),
        ..Look::default()
    }
}

#[test]
fn the_readable_world_lets_an_orphaned_test_run_go() {
    assert!(matches!(
        judge_process("orphan-test-run", &orphan(), &readable()),
        Verdict::Remove(_)
    ));
}

#[test]
fn no_process_list_is_a_keep() {
    let look = Look {
        procs: None,
        ..readable()
    };
    assert_eq!(
        judge_process("orphan-test-run", &orphan(), &look),
        Verdict::keep("its owner cannot be read: the process list is unknown")
    );
}

#[test]
fn no_session_records_is_a_keep() {
    let look = Look {
        sessions_readable: false,
        ..readable()
    };
    assert!(judge_process("closed-ticket-folders", &orphan(), &look).is_keep());
    let folder = judge_folder(
        "closed-ticket-folders",
        &OwnerAnswer::Unknown,
        GitAnswer::Clean,
        &look,
        "/tmp/x",
    );
    assert_eq!(
        folder,
        Verdict::keep("its owner cannot be read: session records unreadable")
    );
}

#[test]
fn git_that_fails_is_a_keep() {
    let look = readable();
    let v = judge_folder(
        "worktrees",
        &OwnerAnswer::NotMine,
        GitAnswer::Unknown,
        &look,
        "/tmp/x",
    );
    assert_eq!(v, Verdict::keep("a git checkout that could not be checked"));
    assert!(judge_folder(
        "worktrees",
        &OwnerAnswer::NotMine,
        GitAnswer::Dirty,
        &look,
        "/tmp/x"
    )
    .is_keep());
    assert!(judge_folder(
        "worktrees",
        &OwnerAnswer::NotMine,
        GitAnswer::Unpushed,
        &look,
        "/tmp/x"
    )
    .is_keep());
}

#[test]
fn a_user_that_cannot_be_read_and_an_unknown_rule_are_keeps() {
    let look = Look {
        user_id: None,
        ..readable()
    };
    assert_eq!(
        judge_process("orphan-test-run", &orphan(), &look),
        Verdict::keep("its user cannot be read")
    );
    assert!(judge_process("no-such-rule", &orphan(), &readable()).is_keep());
    assert!(judge_folder(
        "no-such-rule",
        &OwnerAnswer::NotMine,
        GitAnswer::Clean,
        &readable(),
        "/tmp/x"
    )
    .is_keep());
}

#[test]
fn a_folder_no_rule_reaches_is_a_keep_whatever_is_known() {
    let v = judge_folder(
        "worktrees",
        &OwnerAnswer::NotMine,
        GitAnswer::Clean,
        &readable(),
        "/Users/test/Downloads/a",
    );
    assert_eq!(v, Verdict::keep("no rule reaches Downloads"));
}

#[test]
fn an_item_with_nothing_known_is_kept() {
    assert!(judge(&Item::Process(orphan(), OwnerAnswer::Unknown)).is_keep());
    assert!(judge(&Item::Folder(
        Folder::default(),
        OwnerAnswer::Unknown,
        GitAnswer::Unknown
    ))
    .is_keep());
}

#[test]
fn a_job_app_with_no_board_records_is_a_keep() {
    let app = Process {
        pid: 60,
        ppid: 1,
        uid: 501,
        started_ms: 0,
        command: "/var/jobs/board/wt/proj/T-1-10/dist/proof-app".into(),
        ..Process::default()
    };
    let got = judge_process("gone-job-app", &app, &readable());
    assert!(got.is_keep(), "{got:?}");
}
