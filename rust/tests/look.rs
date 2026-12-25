//! The loop's own look: process, owner and git readings put together for the judge.

use swarmjanitor::look::{
    git_from_outputs, git_of_dir, owner_in, take_look, take_look_with, verdict_of_process, Readings,
};
use swarmjanitor::types::*;

fn p(pid: i32, ppid: i32, uid: u32, cmd: &str) -> Process {
    Process {
        pid,
        ppid,
        uid,
        command: cmd.into(),
        ..Process::default()
    }
}

#[test]
fn a_look_from_a_process_list_is_read_and_carries_the_list() {
    let list = vec![p(1, 0, 0, "launchd"), p(50, 1, 501, "node")];
    let look = take_look(&list, 1_000, 501);
    assert!(look.read);
    assert_eq!(look.user_id, 501);
    assert_eq!(look.now_ms, 1_000);
    assert_eq!(look.procs.as_ref().unwrap().len(), 2);
}

#[test]
fn an_empty_process_list_is_not_a_look() {
    assert!(!take_look(&[], 1, 501).read);
}

#[test]
fn the_owner_of_a_process_follows_its_parent() {
    let list = vec![
        p(1, 0, 0, "launchd"),
        p(50, 1, 501, "orphan"),
        p(60, 50, 501, "child"),
    ];
    assert!(matches!(
        owner_in(&list, &list[1]),
        OwnerAnswer::Over { .. }
    ));
    assert!(matches!(
        owner_in(&list, &list[2]),
        OwnerAnswer::Mine { .. }
    ));
    assert_eq!(
        owner_in(&list, &p(99, 1, 501, "gone")),
        OwnerAnswer::NotMine
    );
}

#[test]
fn git_is_not_a_repo_when_no_git_folder_is_above_and_unknown_otherwise() {
    let base = std::env::temp_dir().join(format!("sj-look-{}", std::process::id()));
    let plain = base.join("plain/deep");
    let repo = base.join("repo/sub");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(base.join("repo/.git")).unwrap();
    assert_eq!(git_of_dir(plain.to_str().unwrap()), GitAnswer::NotARepo);
    assert_eq!(git_of_dir(repo.to_str().unwrap()), GitAnswer::Unknown);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_orphan_process_is_never_removed_with_no_protected_list_read() {
    let list = vec![p(1, 0, 0, "launchd"), p(50, 1, 501, "node")];
    let look = take_look(&list, 1_000, 501);
    // The protected list is not read, so the judge keeps.
    assert!(verdict_of_process(&list, &list[1], &look).is_keep());
}

#[test]
fn readings_fill_the_look_and_an_unread_part_stays_none() {
    let list = vec![p(1, 0, 0, "launchd"), p(50, 1, 501, "node")];
    let reads = Readings {
        owners_readable: true,
        cwd_lsof: Some("p50\nn/work/a\n".into()),
        protected: Some(vec!["/keep".into()]),
        idle_days: 3,
        ..Readings::default()
    };
    let look = take_look_with(&list, 5, 501, &reads);
    assert!(look.owners_readable);
    assert_eq!(look.cwds, Some(vec!["/work/a".to_string()]));
    assert_eq!(look.open_paths, None);
    assert_eq!(look.protected, Some(vec!["/keep".to_string()]));
    assert_eq!(look.idle_days, 3);
    assert!(!take_look_with(&[], 5, 501, &reads).read);
}

#[test]
fn git_text_maps_to_an_answer_and_a_missing_text_is_unknown() {
    assert_eq!(git_from_outputs(Some(" M a\n"), Some("")), GitAnswer::Dirty);
    assert_eq!(
        git_from_outputs(Some(""), Some("abc one\n")),
        GitAnswer::Unpushed
    );
    assert_eq!(git_from_outputs(Some("\n"), Some("\n")), GitAnswer::Clean);
    assert_eq!(git_from_outputs(Some(""), None), GitAnswer::Unknown);
    assert_eq!(git_from_outputs(None, Some("")), GitAnswer::Unknown);
}
