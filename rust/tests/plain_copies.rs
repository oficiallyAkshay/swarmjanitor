//! Plain copies as loop candidates (port of `plainCopies` in `src/worktrees-find.mjs`): a folder with no `.git` whose
//! names hold every top-level name of a known repository's remote branch, and the git questions that give those names.

use std::fs;
use std::path::PathBuf;
use swarmjanitor::find::*;
use swarmjanitor::gitq::*;

fn temp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-rs-pc-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn repo(real: &str, top: Option<&[&str]>) -> KnownRepo {
    KnownRepo {
        real: real.into(),
        top_names: top.map(|t| t.iter().map(|s| s.to_string()).collect()),
    }
}

#[test]
fn plain_copy_with_extra_files_is_found() {
    let root = temp("found");
    let dir = root.join("copy");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("README.md"), "x").unwrap();
    fs::write(dir.join("extra.txt"), "x").unwrap();
    let repos = [
        repo("/nowhere/a", Some(&["README.md", "src", "lib"])),
        repo("/nowhere/b", Some(&["README.md", "src"])),
    ];
    let got = plain_copies(&[dir.to_string_lossy().into_owned()], &repos);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].repo, 1);
    assert_eq!(
        got[0].path,
        fs::canonicalize(&dir).unwrap().to_string_lossy()
    );
}

#[test]
fn unknown_empty_or_missing_names_are_no_copy() {
    let root = temp("none");
    let dir = root.join("copy");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a"), "x").unwrap();
    let repos = [
        repo("/nowhere/a", None),
        repo("/nowhere/b", Some(&[])),
        repo("/nowhere/c", Some(&["a", "b"])),
    ];
    assert!(plain_copies(&[dir.to_string_lossy().into_owned()], &repos).is_empty());
}

#[test]
fn a_known_repository_and_a_missing_folder_are_skipped() {
    let root = temp("skip");
    let dir = root.join("repo");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a"), "x").unwrap();
    let real = fs::canonicalize(&dir)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let repos = [repo(&real, Some(&["a"]))];
    let plain = [
        dir.to_string_lossy().into_owned(),
        root.join("gone").to_string_lossy().into_owned(),
    ];
    assert!(plain_copies(&plain, &repos).is_empty());
}

#[test]
fn git_answers_for_the_top_names() {
    let [sym, newest] = top_ref_args("/r");
    assert_eq!(
        sym,
        ["-C", "/r", "symbolic-ref", "-q", "refs/remotes/origin/HEAD"]
    );
    assert_eq!(newest[2], "for-each-ref");
    assert_eq!(
        top_names_args("/r", "refs/remotes/origin/main")[2..],
        ["ls-tree", "--name-only", "refs/remotes/origin/main"]
    );
    assert_eq!(
        pick_top_ref("refs/remotes/origin/main\n", "x"),
        Some("refs/remotes/origin/main".into())
    );
    assert_eq!(
        pick_top_ref("", " refs/remotes/o/dev \n"),
        Some("refs/remotes/o/dev".into())
    );
    assert_eq!(pick_top_ref("", ""), None);
    assert_eq!(parse_top_names("a\n\nb\n"), vec!["a", "b"]);
}
