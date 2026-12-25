//! `sys::list_subfolders` gives the same folders as `read_dir`: folders only, no links, no files, long names, and
//! more entries than one 8 KB buffer holds (so `getattrlistbulk` is called more than once on a Mac).

use std::fs;
use swarmjanitor::sys::list_subfolders;

fn root(tag: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("sj-bulk-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn lists_only_folders_and_not_links_or_files() {
    let r = root("kinds");
    fs::create_dir(r.join("a")).unwrap();
    fs::create_dir(r.join("b c")).unwrap();
    fs::write(r.join("file"), b"x").unwrap();
    std::os::unix::fs::symlink(r.join("a"), r.join("link")).unwrap();
    let mut got = list_subfolders(&r).unwrap();
    got.sort();
    assert_eq!(got, vec!["a".to_string(), "b c".to_string()]);
    fs::remove_dir_all(&r).unwrap();
}

#[test]
fn reads_more_entries_than_one_buffer_and_long_names() {
    let r = root("many");
    let long = "n".repeat(200);
    for i in 0..600 {
        fs::create_dir(r.join(format!("{long}{i}"))).unwrap();
    }
    let got = list_subfolders(&r).unwrap();
    assert_eq!(got.len(), 600);
    assert!(got.iter().all(|n| n.starts_with(&long)));
    fs::remove_dir_all(&r).unwrap();
}

#[test]
fn a_missing_folder_gives_none() {
    assert!(list_subfolders(std::path::Path::new("/no/such/folder/sj")).is_none());
}
