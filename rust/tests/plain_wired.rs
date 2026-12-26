//! The plain-copy judge wired into the loop's judge: a walk that found a copy of a known repository asks that
//! repository's git about it. Real git on made-up folders; a Linux run reads no process, so the look is given by hand
//! where a `Remove` is wanted, and the routing through `Judging` shows in the reason of a keep.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::gitcli::GitCli;
use swarmjanitor::lookread::{judge_plain_asked, take_look, Judging, Kept, SessionPaths};
use swarmjanitor::run::Judge;
use swarmjanitor::types::Verdict;

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-pw-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

/// A known repository with one pushed commit (its remote is a bare folder next to it), and a plain copy of its files.
fn made(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = tmp(tag);
    let (bare, repo, copy) = (
        root.join("remote.git"),
        root.join("repo"),
        root.join("copy"),
    );
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("a.txt"), "alpha\n").unwrap();
    fs::write(repo.join("src/b.txt"), "beta\n").unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "a.txt", "src/b.txt"]);
    git(&repo, &["commit", "-q", "-m", "one"]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    // The remote's branch as a push would leave it: a tracking ref at the commit, with the remote folder there.
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fs::create_dir_all(copy.join("src")).unwrap();
    fs::write(copy.join("a.txt"), "alpha\n").unwrap();
    fs::write(copy.join("src/b.txt"), "beta\n").unwrap();
    (root, repo, copy)
}

fn text(v: &Verdict) -> &str {
    match v {
        Verdict::Keep(w) | Verdict::Remove(w) | Verdict::Pause(w) => w,
    }
}

fn open_look(h: &Path) -> swarmjanitor::lookread::Taken {
    let paths = SessionPaths::under(h.to_str().unwrap());
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    // Far past the idle days, nothing running: what a Mac read gives for a quiet machine.
    taken.look.read = true;
    taken.look.now_ms = 4_000_000_000_000;
    taken.look.owners_readable = true;
    taken.look.cwds = Some(vec![]);
    taken.look.open_paths = Some(vec![]);
    taken.look.procs = Some(vec![]);
    taken.look.unreadable_may_be_in = false;
    taken
}

#[test]
fn a_copy_of_a_pushed_commit_is_judged_by_the_git_of_its_repository() {
    let (root, repo, copy) = made("match");
    let mut taken = open_look(&root);
    let g = GitCli::new(repo.to_str().unwrap());
    let (v, _) = judge_plain_asked(&mut taken, copy.to_str().unwrap(), &g);
    assert!(
        matches!(&v, Verdict::Remove(w) if w.contains("a plain copy whose files all match commit")),
        "{v:?}"
    );
    assert!(g.starts.get() >= 3, "git was asked: {}", g.starts.get());
    // A changed file matches no commit: kept, with the plain-copy reason.
    fs::write(copy.join("a.txt"), "changed\n").unwrap();
    let (v, _) = judge_plain_asked(&mut taken, copy.to_str().unwrap(), &g);
    assert!(text(&v).contains("match no commit"), "{v:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_loops_judge_sends_a_plain_copies_folder_to_that_judge_and_no_other_folder() {
    let (root, repo, copy) = made("route");
    let mut j = Judging::new(SessionPaths::under(root.to_str().unwrap()), None, 0, None);
    j.begin();
    let c = copy.to_str().unwrap().to_string();
    let unrouted = j.ask_rule(&c, Some("plain-copies")).0;
    j.note_plain(vec![(c.clone(), repo.to_str().unwrap().to_string())]);
    let routed = j.ask_rule(&c, Some("plain-copies")).0;
    // The same folder answers differently once the walk has named its repository: the plain-copy judge speaks.
    assert_ne!(text(&unrouted), text(&routed), "{unrouted:?} {routed:?}");
    // A folder of another rule is not sent to it.
    let other = j.ask_rule(&c, Some("dev-caches")).0;
    assert_eq!(text(&other), text(&unrouted));
    let _ = fs::remove_dir_all(&root);
}
