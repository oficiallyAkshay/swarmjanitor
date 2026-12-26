//! The git object reader gives the same top-level names as `git ls-tree` for a packed, a delta-packed and a loose
//! remote branch. The test starts git to build the repositories (the engine never does).

use std::fs;
use std::path::Path;
use std::process::Command;
use swarmjanitor::gitobj::{remote_top_names, TopMemo};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn tmp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("sj-gitobj-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn the_remote_branch_names_match_git_loose_then_packed() {
    let root = tmp("names");
    let up = root.join("up");
    fs::create_dir_all(&up).unwrap();
    git(&up, &["init", "-q", "-b", "main"]);
    // Many versions of a big file, so a pack holds deltas.
    for i in 0..30 {
        fs::write(
            up.join("big.txt"),
            format!("{}line {i}\n", "same line of text\n".repeat(400)),
        )
        .unwrap();
        fs::write(up.join("README.md"), format!("v{i}")).unwrap();
        fs::create_dir_all(up.join("src")).unwrap();
        fs::write(up.join("src/a.rs"), format!("fn a{i}() {{}}")).unwrap();
        git(&up, &["add", "-A"]);
        git(&up, &["commit", "-q", "-m", &format!("c{i}")]);
    }
    let want = sorted(
        git(&up, &["ls-tree", "--name-only", "HEAD"])
            .lines()
            .map(String::from)
            .collect(),
    );
    let copy = root.join("copy");
    git(
        &root,
        &["clone", "-q", up.to_str().unwrap(), copy.to_str().unwrap()],
    );
    assert_eq!(sorted(remote_top_names(&copy).expect("cloned")), want);
    git(
        &copy,
        &["repack", "-a", "-d", "-q", "--depth=50", "--window=50"],
    );
    assert_eq!(sorted(remote_top_names(&copy).expect("repacked")), want);
    git(&copy, &["pack-refs", "--all"]);
    assert_eq!(sorted(remote_top_names(&copy).expect("packed refs")), want);
    let loose = root.join("loose");
    git(
        &root,
        &["init", "-q", "-b", "main", loose.to_str().unwrap()],
    );
    fs::write(loose.join("x.txt"), "x").unwrap();
    git(&loose, &["add", "-A"]);
    git(&loose, &["commit", "-q", "-m", "x"]);
    git(&loose, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    // No origin/HEAD: the newest remote ref stands in.
    assert_eq!(
        remote_top_names(&loose).expect("loose"),
        vec!["x.txt".to_string()]
    );
    git(
        &loose,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    assert_eq!(
        remote_top_names(&loose).expect("loose with head"),
        vec!["x.txt".to_string()]
    );
    // No remote branch: nothing to copy.
    let bare = root.join("bare");
    git(&root, &["init", "-q", "-b", "main", bare.to_str().unwrap()]);
    assert!(remote_top_names(&bare).is_none());
    // The memo answers the same, twice.
    let mut memo = TopMemo::default();
    let a = memo.names(copy.to_str().unwrap());
    assert_eq!(a, memo.names(copy.to_str().unwrap()));
    assert_eq!(sorted(a.unwrap()), want);
    let _ = fs::remove_dir_all(&root);
}
