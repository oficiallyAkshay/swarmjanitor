//! Plain copies in the loop: git's answer for a remote's top-level names, kept in a memo while the remote branch
//! it was read from is unchanged, and a folder that copies a known repository found as a walk candidate.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use swarmjanitor::consts::MEMO_MS;
use swarmjanitor::gitq::{remote_top_names, top_stamp, TopMemo};
use swarmjanitor::gitrun::{run_git, GIT_TIMEOUT};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, PlainAsk, WalkJob};

fn temp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-rs-pcl-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

/// A made-up repository folder whose remote HEAD names `refs/remotes/origin/main`.
fn fake_remote(repo: &Path) {
    let remotes = repo.join(".git/refs/remotes/origin");
    fs::create_dir_all(&remotes).unwrap();
    fs::write(remotes.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
    fs::write(remotes.join("main"), "0000\n").unwrap();
}

/// What git would print for the three questions, and how many times it was asked.
fn answer(args: &[String], asked: &mut u32) -> String {
    *asked += 1;
    match args[2].as_str() {
        "symbolic-ref" => "refs/remotes/origin/main\n".into(),
        "ls-tree" => "README.md\nsrc\n".into(),
        _ => String::new(),
    }
}

#[test]
fn an_unchanged_remote_branch_is_asked_once_and_a_changed_one_again() {
    let repo = temp("memo").join("r");
    fake_remote(&repo);
    let real = repo.to_string_lossy().into_owned();
    let mut asked = 0;
    let mut memo = TopMemo::default();
    let mut run = |a: &[String]| answer(a, &mut asked);
    let first = remote_top_names(&real, &mut memo, 1_000, &mut run);
    assert_eq!(
        first,
        Some(vec!["README.md".to_string(), "src".to_string()])
    );
    let again = remote_top_names(&real, &mut memo, 2_000, &mut run);
    assert_eq!(again, first);
    assert_eq!(
        asked, 2,
        "symbolic-ref and ls-tree once; the second call came from the memo"
    );
    // The remote branch moves: its file is replaced, so its stamp differs and git is asked again.
    let before = top_stamp(&real).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let main = repo.join(".git/refs/remotes/origin/main");
    fs::remove_file(&main).unwrap();
    fs::write(&main, "1111\n").unwrap();
    assert_ne!(top_stamp(&real).unwrap(), before);
    let mut run = |a: &[String]| answer(a, &mut asked);
    remote_top_names(&real, &mut memo, 3_000, &mut run);
    assert_eq!(asked, 4);
    // An answer unused for a day leaves the memo; another repository's later answer sweeps it.
    let other = temp("memo2").join("o");
    fake_remote(&other);
    let mut run = |a: &[String]| answer(a, &mut asked);
    remote_top_names(
        &other.to_string_lossy(),
        &mut memo,
        3_000 + MEMO_MS + 1,
        &mut run,
    );
    assert_eq!(memo.len(), 1);
}

#[test]
fn no_remote_head_means_no_stamp_and_nothing_is_kept() {
    let repo = temp("nostamp").join("r");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let real = repo.to_string_lossy().into_owned();
    assert_eq!(top_stamp(&real), None);
    let mut asked = 0;
    let mut memo = TopMemo::default();
    let mut run = |a: &[String]| answer(a, &mut asked);
    remote_top_names(&real, &mut memo, 1, &mut run);
    remote_top_names(&real, &mut memo, 2, &mut run);
    assert!(memo.is_empty());
    assert_eq!(asked, 4);
}

#[test]
fn a_failed_git_gives_no_names() {
    let repo = temp("fail").join("r");
    fs::create_dir_all(&repo).unwrap();
    let mut memo = TopMemo::default();
    let mut run = |_: &[String]| String::new();
    assert_eq!(
        remote_top_names(&repo.to_string_lossy(), &mut memo, 1, &mut run),
        None
    );
}

#[test]
fn real_git_gives_the_top_level_names_of_the_remote_branch() {
    let repo = temp("real").join("r");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    if !git(&["init", "-q"]) {
        return; // no git on this machine
    }
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/a.txt"), "a").unwrap();
    fs::write(repo.join("README.md"), "r").unwrap();
    assert!(git(&["add", "."]));
    assert!(git(&["commit", "-q", "-m", "one"]));
    assert!(git(&["update-ref", "refs/remotes/origin/main", "HEAD"]));
    assert!(git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main"
    ]));
    let mut memo = TopMemo::default();
    let mut run = |a: &[String]| run_git(a, GIT_TIMEOUT);
    let names = remote_top_names(&repo.to_string_lossy(), &mut memo, 1, &mut run).unwrap();
    assert_eq!(names, vec!["README.md".to_string(), "src".to_string()]);
    assert_eq!(memo.len(), 1);
    // A folder that is no repository answers nothing.
    let none = temp("real-none");
    assert_eq!(
        run_git(
            &[
                "-C".into(),
                none.to_string_lossy().into_owned(),
                "ls-tree".into(),
                "HEAD".into()
            ],
            GIT_TIMEOUT
        ),
        ""
    );
}

#[test]
fn the_loop_finds_a_plain_copy_as_a_candidate_and_asks_git_once() {
    let root = temp("loop");
    let known = root.join("known");
    fake_remote(&known);
    fs::create_dir_all(known.join("src")).unwrap();
    // The copy holds every top-level name of the remote branch, and one more.
    let copy = root.join("copy");
    fs::create_dir_all(copy.join("src")).unwrap();
    fs::write(copy.join("README.md"), "r").unwrap();
    fs::write(copy.join("notes.txt"), "n").unwrap();
    // A folder that holds only one of the names is no copy.
    let other = root.join("other");
    fs::create_dir_all(other.join("src")).unwrap();
    let mut asked = 0;
    let mut memo = TopMemo::default();
    let mut run = |a: &[String]| answer(a, &mut asked);
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 1,
        cache_file: None,
        owns_cache: false,
        look: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: None,
        transcripts: None,
        look_rules: None,
        plain: Some(PlainAsk {
            run: &mut run,
            memo: &mut memo,
        }),
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(2), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walks: Vec<&str> = text.lines().filter(|l| l.contains("\"walk\"")).collect();
    assert_eq!(walks.len(), 2);
    for w in &walks {
        assert!(w.contains("\"plainCopies\":1"), "{w}");
        assert!(w.contains("\"candidates\":2"), "{w}");
    }
    assert_eq!(
        asked, 2,
        "two walks, one set of git questions: the memo answered the second"
    );
}
