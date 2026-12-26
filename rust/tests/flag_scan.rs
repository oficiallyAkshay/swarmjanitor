//! The bulk scans of a candidate folder (`lookread::flagged_in`, `git_of_folder`) on a real folder. Mac only: the
//! flag is set with `chflags`.
#![cfg(target_os = "macos")]

use swarmjanitor::lookread::{flagged_in, git_of_folder};
use swarmjanitor::types::GitAnswer;

#[test]
fn a_flagged_file_deep_inside_is_named_by_the_bulk_scan_and_a_git_entry_deep_inside_is_unknown() {
    let d = std::env::temp_dir().join(format!("sj_flag_scan_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let deep = d.join("a").join("b");
    std::fs::create_dir_all(&deep).unwrap();
    let f = deep.join("locked.txt");
    std::fs::write(&f, b"x").unwrap();
    std::fs::write(d.join("plain.txt"), b"x").unwrap();
    let set = |flag: &str| {
        std::process::Command::new("chflags")
            .args([flag, f.to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    };
    assert!(set("uchg"));
    let found = flagged_in(d.to_str().unwrap());
    assert!(set("nouchg"));
    assert_eq!(found, vec![f.to_string_lossy().into_owned()]);
    assert!(flagged_in(d.to_str().unwrap()).is_empty());
    assert_eq!(git_of_folder(d.to_str().unwrap()), GitAnswer::NotARepo);
    std::fs::create_dir_all(deep.join(".git")).unwrap();
    assert_eq!(git_of_folder(d.to_str().unwrap()), GitAnswer::Unknown);
    let _ = std::fs::remove_dir_all(&d);
}
