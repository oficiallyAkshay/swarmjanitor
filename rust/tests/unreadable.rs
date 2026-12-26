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

#[test]
fn an_idle_tool_server_needs_heat_open_files_and_a_readable_never_touch_list() {
    use swarmjanitor::shapes::{find, FindCtx, OpenFile};
    let at = |pid, ppid, cmd: &str, min: i64| Process {
        pid,
        ppid,
        uid: 501,
        started_ms: 1_800_000_000_000 - min * 60_000,
        command: cmd.into(),
        ..Process::default()
    };
    let procs = vec![
        at(5, 1, "claude", 300),
        at(11, 5, "node /opt/tools/files-server", 120),
        at(12, 5, "node /opt/tools/files-server", 120),
    ];
    let mut files = std::collections::HashMap::new();
    files.insert(
        11,
        vec![OpenFile {
            kind: "IPv4".into(),
            dev: "0x1".into(),
            name: "127.0.0.1:1->127.0.0.1:2".into(),
        }],
    );
    files.insert(12, Vec::new());
    let ctx = FindCtx {
        hot: true,
        now_ms: 1_800_000_000_000,
        idle_minutes: 10.0,
        open_files: Some(files),
        ..FindCtx::default()
    };
    let pids = |c: &FindCtx| {
        find("idle-tool-servers", &procs, c)
            .iter()
            .map(|p| p.pid)
            .collect::<Vec<_>>()
    };
    assert_eq!(pids(&ctx), vec![12]);
    assert!(
        pids(&FindCtx {
            hot: false,
            ..ctx.clone()
        })
        .is_empty(),
        "a cool Mac keeps every copy"
    );
    assert!(
        pids(&FindCtx {
            open_files: None,
            ..ctx.clone()
        })
        .is_empty(),
        "no open files, no proof"
    );
    assert!(
        pids(&FindCtx {
            never_touch_set: true,
            ..ctx.clone()
        })
        .is_empty(),
        "a pattern list it cannot read keeps it"
    );
}
