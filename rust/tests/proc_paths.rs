//! The working folder and open files of a real process, read with `proc_pidinfo` and checked against a file and a
//! folder this test controls.

#![cfg(target_os = "macos")]

use swarmjanitor::proc_paths;

#[test]
fn this_process_shows_its_working_folder_and_a_file_it_holds_open() {
    let dir = std::env::temp_dir().join(format!("sj-proc-paths-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("held.txt");
    let held = std::fs::File::create(&file).unwrap();
    let want = std::fs::canonicalize(&file).unwrap();
    let paths = proc_paths(std::process::id() as i32).unwrap();
    assert!(paths.cwd.is_some(), "the working folder is read");
    let open: Vec<_> = paths
        .open
        .iter()
        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.into()))
        .collect();
    assert!(open.contains(&want), "the open file is named: {open:?}");
    drop(held);
    let after = proc_paths(std::process::id() as i32).unwrap();
    let still = after
        .open
        .iter()
        .any(|p| std::fs::canonicalize(p).is_ok_and(|c| c == want));
    assert!(!still, "a closed file is no longer named");
    std::fs::remove_dir_all(&dir).unwrap();
}
