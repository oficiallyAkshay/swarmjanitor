//! The loop's own look: process, owner and git readings put together for the judge.

use swarmjanitor::look::{git_of_dir, owner_in, take_look, verdict_of_process};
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
    assert!(matches!(owner_in(&list, &list[1]), OwnerAnswer::Over { .. }));
    assert!(matches!(owner_in(&list, &list[2]), OwnerAnswer::Mine { .. }));
    assert_eq!(owner_in(&list, &p(99, 1, 501, "gone")), OwnerAnswer::NotMine);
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
