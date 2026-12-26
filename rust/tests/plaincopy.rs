//! The plain-copy judge: the tree id equals git's own, and the rule asks git last.
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::judge::Look;
use swarmjanitor::plaincopy::*;
use swarmjanitor::types::{OwnerAnswer, Verdict};

const DAY: i64 = 24 * 60 * 60_000;

fn scratch(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-plain-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}");
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

fn fill(d: &Path) {
    fs::write(d.join("a.txt"), "hello\n").unwrap();
    fs::write(d.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(d.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(d.join("sub/deep")).unwrap();
    fs::write(d.join("sub/deep/b.bin"), vec![7u8; 100_000]).unwrap();
    fs::write(d.join("sub-x"), "x").unwrap();
    symlink("a.txt", d.join("ln")).unwrap();
    fs::create_dir_all(d.join("node_modules/p")).unwrap();
    fs::write(d.join("node_modules/p/i.js"), "x").unwrap();
    fs::create_dir_all(d.join("emptydir")).unwrap();
}

#[test]
fn hashes_match_known_vectors() {
    let h = |a, s: &[u8]| {
        let mut h = Hasher::new(a);
        h.update(s);
        hex(&h.finish())
    };
    assert_eq!(
        h(Algo::Sha1, b"abc"),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        h(Algo::Sha256, b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let long = vec![b'a'; 1000];
    assert_eq!(
        h(Algo::Sha1, &long),
        "291e9a6c66994949b57ba5e650361e98fc36b1ba"
    );
}

#[test]
fn tree_id_is_the_one_git_stores() {
    for (fmt, algo) in [("sha1", Algo::Sha1), ("sha256", Algo::Sha256)] {
        let d = scratch(&format!("tree-{fmt}"));
        if Command::new("git")
            .args(["init", "-q", &format!("--object-format={fmt}")])
            .arg(&d)
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            continue;
        }
        fill(&d);
        git(&d, &["config", "core.fileMode", "true"]);
        // git does not store empty folders or the cache folder when it is ignored.
        fs::write(d.join(".gitignore"), "node_modules/\n").unwrap();
        git(&d, &["add", "-A"]);
        let want = git(&d, &["write-tree"]);
        // The copy holds the same files, without the `.git` folder.
        let copy = scratch(&format!("copy-{fmt}"));
        fill(&copy);
        fs::write(copy.join(".gitignore"), "node_modules/\n").unwrap();
        assert_eq!(folder_tree_id(&copy, algo).unwrap().unwrap(), want, "{fmt}");
    }
}

struct Fake {
    tree: std::cell::RefCell<Vec<String>>,
    found: Option<String>,
    holds: Option<bool>,
}
impl GitSource for Fake {
    fn algo(&self) -> Algo {
        Algo::Sha1
    }
    fn commit_of_tree(&self, tree: &str) -> Result<Option<String>, String> {
        self.tree.borrow_mut().push(tree.to_string());
        Ok(self.found.clone())
    }
    fn remote_holds(&self, _: &str) -> Option<bool> {
        self.holds
    }
}

fn look() -> Look {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    Look {
        read: true,
        now_ms: now + 30 * DAY,
        idle_days: 7,
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    }
}

fn fake(found: Option<&str>, holds: Option<bool>) -> Fake {
    Fake {
        tree: Default::default(),
        found: found.map(String::from),
        holds,
    }
}

#[test]
fn a_copy_that_matches_a_pushed_commit_goes() {
    let d = scratch("goes");
    fill(&d);
    let g = fake(Some("0123456789abcdef0123"), Some(true));
    let a = judge_plain_copy(d.to_str().unwrap(), &OwnerAnswer::NotMine, &look(), &g);
    assert!(
        matches!(&a.verdict, Verdict::Remove(w) if w.contains("0123456789ab")),
        "{:?}",
        a.verdict
    );
    assert_eq!(g.tree.borrow().len(), 1);
}

#[test]
fn each_keep_stops_before_git_is_asked() {
    let d = scratch("keeps");
    fill(&d);
    let p = d.to_str().unwrap();
    let g = fake(Some("abc"), Some(true));
    let keep = |a: &swarmjanitor::plaincopy::PlainAnswer| match &a.verdict {
        Verdict::Keep(w) => w.clone(),
        v => panic!("{v:?}"),
    };
    // A live owner.
    let a = judge_plain_copy(p, &OwnerAnswer::Mine { who: "s".into() }, &look(), &g);
    assert_eq!((keep(&a).contains("alive"), a.question), (true, 2));
    // A process inside.
    let mut l = look();
    l.cwds = Some(vec![p.to_string()]);
    assert_eq!(
        judge_plain_copy(p, &OwnerAnswer::NotMine, &l, &g).question,
        3
    );
    // Changed lately.
    let mut l = look();
    l.now_ms = fs::metadata(p).unwrap().mtime() * 1000;
    assert_eq!(
        judge_plain_copy(p, &OwnerAnswer::NotMine, &l, &g).question,
        7
    );
    // A git link.
    let linked = scratch("linked");
    fs::create_dir(linked.join(".git")).unwrap();
    assert!(keep(&judge_plain_copy(
        linked.to_str().unwrap(),
        &OwnerAnswer::NotMine,
        &look(),
        &g
    ))
    .contains("git link"));
    // A link out.
    let out = scratch("linkout");
    fs::write(out.join("f"), "x").unwrap();
    symlink("/etc", out.join("e")).unwrap();
    assert_eq!(
        keep(&judge_plain_copy(
            out.to_str().unwrap(),
            &OwnerAnswer::NotMine,
            &look(),
            &g
        )),
        "a link out"
    );
    // A nested repository.
    let nest = scratch("nest");
    fs::create_dir_all(nest.join("x/.git")).unwrap();
    assert_eq!(
        keep(&judge_plain_copy(
            nest.to_str().unwrap(),
            &OwnerAnswer::NotMine,
            &look(),
            &g
        )),
        "a nested repository"
    );
    assert!(g.tree.borrow().is_empty(), "git was asked");
    // No commit has its files, or the remote is gone, or git could not say.
    let no = fake(None, Some(true));
    assert_eq!(
        keep(&judge_plain_copy(p, &OwnerAnswer::NotMine, &look(), &no)),
        UNMATCHED_COPY
    );
    let gone = fake(Some("abc"), Some(false));
    assert!(
        keep(&judge_plain_copy(p, &OwnerAnswer::NotMine, &look(), &gone))
            .contains("no remote that still exists")
    );
    let unsure = fake(Some("abc"), None);
    assert!(judge_plain_copy(p, &OwnerAnswer::NotMine, &look(), &unsure)
        .verdict
        .is_keep());
    // A look nobody took keeps.
    assert!(
        judge_plain_copy(p, &OwnerAnswer::NotMine, &Look::default(), &g)
            .verdict
            .is_keep()
    );
}

#[test]
fn the_log_line_names_the_commit_of_its_tree() {
    assert_eq!(
        commit_of_tree_line("aa11 bb22\n", "aa11"),
        Some("bb22".into())
    );
    assert_eq!(commit_of_tree_line("aa112 bb22", "aa11"), None);
}
