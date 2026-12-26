//! The finished-board-runs rule, ported from `src/rules/finished-board-runs.mjs`: its finder (run folders right inside a
//! board's worktrees folder or one level down inside a repository folder; a linked worktree is another rule's).

use std::fs;

use swarmjanitor::foldrules::{find_finished_board_runs, FOLDER_PORTED};
use swarmjanitor::rulejudge::not_ported;

#[test]
fn finished_board_runs_is_no_longer_named_as_not_ported() {
    assert!(FOLDER_PORTED.contains(&"finished-board-runs"));
    assert!(!not_ported().contains(&"finished-board-runs"));
}

#[test]
fn the_finder_reads_one_level_down_and_leaves_linked_worktrees_and_files() {
    let root = std::env::temp_dir().join(format!("sj-fbr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let wt = root.join("wt");
    fs::create_dir_all(wt.join("repo-a/run-1")).unwrap();
    fs::create_dir_all(wt.join("repo-a/run-2")).unwrap();
    fs::create_dir_all(wt.join("run-top")).unwrap();
    fs::create_dir_all(wt.join("linked")).unwrap();
    fs::write(wt.join("linked/.git"), b"gitdir: x").unwrap();
    fs::write(wt.join("a-file"), b"x").unwrap();
    let wt = wt.canonicalize().unwrap();
    let w = wt.to_string_lossy().to_string();
    // The board's records name `run-top` and `linked`; `repo-a` is a repository folder.
    let named = |p: &str| p.ends_with("/run-top") || p.ends_with("/linked");
    let got = find_finished_board_runs(&[w.clone(), format!("{w}/missing")], &named);
    assert_eq!(
        got,
        vec![
            format!("{w}/repo-a/run-1"),
            format!("{w}/repo-a/run-2"),
            format!("{w}/run-top"),
        ]
    );
    let _ = fs::remove_dir_all(&root);
}
