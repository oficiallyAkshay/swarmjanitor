//! The port of the disk walk and its cache (OSS-5004): the same candidates as Node over 50,000 folders, a repeat
//! walk that opens nothing, a walk that rests while memory is hot, and the pure parts (git porcelain, live folders,
//! cache reuse). The tree layout is the one of `test/rust-walk-parity.test.mjs`; both sides compare to one golden file.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::cache::*;
use swarmjanitor::find::*;
use swarmjanitor::gitq::*;
use swarmjanitor::liveness::*;
use swarmjanitor::walk::{Pacer, Walker};

fn temp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-rs-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

/// The layout of `buildTree` in the Node parity test; gives the folder count (the root counts).
fn build_tree(root: &Path) -> usize {
    let mut n = 1;
    let mut dir = |p: PathBuf| {
        fs::create_dir(p).unwrap();
        n += 1;
    };
    for g in 0..100 {
        let gp = root.join(format!("g{g:03}"));
        dir(gp.clone());
        if g % 10 == 3 {
            dir(gp.join(".git"));
        }
        if g % 10 == 7 {
            fs::write(gp.join(".git"), "gitdir: /nowhere\n").unwrap();
        }
        for p in 0..4 {
            let pp = gp.join(format!("p{p}"));
            dir(pp.clone());
            if p == 0 {
                dir(pp.join(".git"));
            }
            if p == 1 {
                fs::write(pp.join(".git"), "gitdir: /nowhere\n").unwrap();
            }
        }
        dir(gp.join("node_modules"));
        dir(gp.join(".dot"));
        let bulk = gp.join("bulk");
        dir(bulk.clone());
        let k = 490 + if g == 99 { 89 } else { 0 };
        for i in 0..k {
            dir(bulk.join(format!("c{i}")));
        }
    }
    n
}

fn golden(key: &str) -> Vec<String> {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/walk-50k.json"),
    )
    .unwrap();
    let start = text.find(&format!("\"{key}\": [")).unwrap();
    let rest = &text[start..];
    let body = &rest[rest.find('[').unwrap() + 1..rest.find(']').unwrap()];
    body.lines()
        .filter_map(|l| {
            l.trim()
                .trim_end_matches(',')
                .strip_prefix('"')
                .and_then(|l| l.strip_suffix('"'))
                .map(String::from)
        })
        .collect()
}

fn rel(root: &Path, list: &[String]) -> Vec<String> {
    let mut v: Vec<String> = list
        .iter()
        .map(|p| {
            Path::new(p)
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    v.sort();
    v
}

fn calm<'a>(hot: &'a mut dyn FnMut() -> bool, rest: &'a mut dyn FnMut()) -> Pacer<'a> {
    let mut p = Pacer::new(hot, rest);
    p.slice_ms = u64::MAX;
    p
}

#[test]
fn rust_finds_the_same_candidates_as_node_over_50000_folders() {
    let root = temp("parity");
    assert_eq!(build_tree(&root), 50_000);
    let r = find_code_repos(&[root.to_string_lossy().into_owned()]);
    assert_eq!(rel(&root, &r.found), golden("found"));
    assert_eq!(rel(&root, &r.plain), golden("plain"));
    assert!(r.refused.is_empty());
    // The folder cache sees every one of the 50,000 folders, and a repeat pass opens none of them.
    let (mut hot, mut rest) = (|| false, || {});
    let mut w = Walker::new();
    let first = w.pass(root.to_str().unwrap(), &mut calm(&mut hot, &mut rest));
    assert_eq!(first.folders, 50_000);
    assert_eq!(first.changed.len(), 50_000);
    let again = w.pass(root.to_str().unwrap(), &mut calm(&mut hot, &mut rest));
    assert_eq!(
        (again.folders, again.opened, again.changed.len()),
        (50_000, 0, 0)
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_repeat_pass_opens_only_what_changed() {
    let root = temp("changed");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("c")).unwrap();
    let (mut hot, mut rest) = (|| false, || {});
    let mut w = Walker::new();
    let r = root.to_str().unwrap();
    assert_eq!(w.pass(r, &mut calm(&mut hot, &mut rest)).folders, 4);
    fs::create_dir(root.join("a/b/new")).unwrap();
    let p = w.pass(r, &mut calm(&mut hot, &mut rest));
    assert_eq!(p.folders, 5);
    let mut ch: Vec<&str> = p
        .changed
        .iter()
        .map(|s| s.strip_prefix(r).unwrap())
        .collect();
    ch.sort();
    assert_eq!(ch, vec!["/a/b", "/a/b/new"]);
    assert_eq!(p.opened, 2);
    fs::remove_dir(root.join("c")).unwrap();
    assert_eq!(w.pass(r, &mut calm(&mut hot, &mut rest)).folders, 4);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_walk_rests_while_memory_is_hot_and_reads_nothing_meanwhile() {
    let root = temp("hot");
    fs::create_dir_all(root.join("a")).unwrap();
    let rests = std::cell::Cell::new(0);
    let hot = std::cell::Cell::new(true);
    let late = root.join("late");
    let mut is_hot = || hot.get();
    // Each rest is one wait of the walk. On the third, memory cools and a folder appears. A walk that had read the
    // root before it rested would miss that folder; one that rests first finds it.
    let mut rest = || {
        rests.set(rests.get() + 1);
        if rests.get() == 3 {
            fs::create_dir(&late).unwrap();
            hot.set(false);
        }
    };
    let mut pacer = Pacer::new(&mut is_hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let p = Walker::new().pass(root.to_str().unwrap(), &mut pacer);
    assert_eq!(rests.get(), 3);
    assert_eq!(p.folders, 3, "the root, a and late");
    assert!(p.changed.iter().any(|c| c.ends_with("/late")));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_slice_of_work_ends_in_a_rest() {
    let root = temp("slice");
    fs::create_dir_all(root.join("a")).unwrap();
    let rests = std::cell::Cell::new(0);
    let mut hot = || false;
    let mut rest = || rests.set(rests.get() + 1);
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = 0;
    Walker::new().pass(root.to_str().unwrap(), &mut pacer);
    assert_eq!(rests.get(), 2, "one rest before each of the two folders");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_root_that_is_missing_a_link_or_a_file_is_refused_by_name() {
    let root = temp("refused");
    fs::write(root.join("file"), "x").unwrap();
    std::os::unix::fs::symlink(&root, root.join("link")).unwrap();
    let r = find_code_repos(&[
        root.join("gone").to_string_lossy().into_owned(),
        root.join("link").to_string_lossy().into_owned(),
        root.join("file").to_string_lossy().into_owned(),
    ]);
    assert_eq!(r.refused.len(), 3);
    assert!(
        r.refused[0].ends_with("(missing)")
            && r.refused[1].ends_with("(a link)")
            && r.refused[2].ends_with("(not a folder)")
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn scratch_groups_are_named_as_node_names_them() {
    for ok in ["s", "-a-b", "C--Users", "c--x"] {
        assert!(is_scratch_group(ok), "{ok}");
    }
    for no in ["sx", "ab", "x-", "1--a", ""] {
        assert!(!is_scratch_group(no), "{no}");
    }
    let root = temp("scratch");
    fs::create_dir_all(root.join("-p/one")).unwrap();
    fs::create_dir_all(root.join("s/two")).unwrap();
    fs::create_dir_all(root.join("other/three")).unwrap();
    fs::write(root.join("-p/file"), "x").unwrap();
    let mut got = scratch_candidates(root.to_str().unwrap());
    got.sort();
    assert_eq!(got.len(), 2);
    assert!(got[0].ends_with("-p/one") && got[1].ends_with("s/two"));
    assert_eq!(roots_of(""), None);
    assert_eq!(roots_of("none"), Some(vec![]));
    assert_eq!(roots_of("/a:rel:/b"), Some(vec!["/a".into(), "/b".into()]));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_worktree_porcelain_parses_as_node_parses_it() {
    let text = "junk\nworktree /r\nHEAD abc\nbranch refs/heads/main\n\nworktree /r/w1\nHEAD def\nbranch refs/heads/feat/x\nlocked reason\n\nworktree /r/w2\nHEAD 123\ndetached\nprunable gone\n";
    let recs = parse_worktree_porcelain(text);
    assert_eq!(recs.len(), 3);
    assert_eq!(
        (
            recs[0].path.as_str(),
            recs[0].branch.as_deref(),
            recs[0].head_sha.as_deref()
        ),
        ("/r", Some("main"), Some("abc"))
    );
    assert_eq!(recs[1].branch.as_deref(), Some("feat/x"));
    assert!(recs[1].locked && !recs[1].detached);
    assert!(recs[2].detached && recs[2].prunable && recs[2].branch.is_none());
    assert!(parse_worktree_porcelain("").is_empty());
}

#[test]
fn protected_branches_and_the_guarded_git_arguments() {
    assert_eq!(protected_branches(None), vec!["main", "master"]);
    assert_eq!(
        protected_branches(Some("trunk")),
        vec!["main", "master", "trunk"]
    );
    assert_eq!(protected_branches(Some("main")), vec!["main", "master"]);
    let a = guarded_args(&["status"]);
    assert_eq!(a[0], "--no-optional-locks");
    assert_eq!(a.last().unwrap(), "status");
    assert!(a.contains(&"core.hooksPath=/dev/null".to_string()));
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
        "GIT_CONFIG_PARAMETERS",
    ] {
        assert!(is_git_pointer(v), "{v}");
    }
    assert!(!is_git_pointer("HOME"));
}

#[test]
fn a_folder_with_a_live_process_inside_is_never_free_and_an_unknown_list_fails_closed() {
    let dir = temp("live");
    let d = dir.to_string_lossy().into_owned();
    let inside = vec![format!("{d}/sub")];
    let outside = vec![format!("{d}x/sub"), "/elsewhere".to_string()];
    assert_eq!(dir_has_live_cwd(Some(&inside), &d, false), Some(true));
    assert_eq!(
        dir_has_live_cwd(Some(std::slice::from_ref(&d)), &d, false),
        Some(true)
    );
    assert_eq!(dir_has_live_cwd(Some(&outside), &d, false), Some(false));
    assert_eq!(dir_has_live_cwd(None, &d, false), None);
    assert_eq!(dir_has_live_cwd(Some(&outside), &d, true), None);
    assert!(within("/a/b", "/a") && within("/a", "/a") && !within("/ab", "/a"));
    let parsed = parse_lsof_cwds("p1\nn/plain\nn/sp\\x20ace\nn\nfcwd\n");
    assert_eq!(parsed, vec!["/plain", "/sp\\x20ace", "/sp ace"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn aging_is_spread_over_paths_and_a_cached_keep_holds_until_its_time() {
    // Values read from Node's agingUntil in src/slow.mjs.
    assert_eq!(aging_until("", 0, 900_000), 450_000);
    assert_eq!(aging_until("/tmp/a", 0, 900_000), 602_556);
    assert_eq!(aging_until("/résumé/ü/𝄞", 1_000, 900_000), 552_468);
    let mut hit = OwnKeep {
        keep: "has an owner".into(),
        question: 2 + 3,
        print: "p1".into(),
        until: 1_000,
        ..Default::default()
    };
    // Before `until`: held with no look at the item.
    assert_eq!(
        reuse_own("/x", &mut hit, 500, || panic!(
            "the print is not read before until"
        )),
        Reuse::Hold
    );
    // After `until`: the print is read; a match holds and moves `until`; a change asks.
    assert_eq!(
        reuse_own("/x", &mut hit, 2_000, || Some("p1".into())),
        Reuse::Hold
    );
    assert!(hit.until > 2_000);
    hit.until = 0;
    assert_eq!(
        reuse_own("/x", &mut hit, 2_000, || Some("p2".into())),
        Reuse::Ask
    );
    assert_eq!(reuse_own("/x", &mut hit, 2_000, || None), Reuse::Ask);
    // Transient, passing and while-keeps are never reused as an own keep.
    for (keep, q) in [
        ("lsof failed", 0),
        ("session records unreadable", 0),
        ("its owner is alive", 2),
        ("changed too recently", 7),
        ("process 12 is running", 0),
        ("x", 3),
        ("x", 8),
    ] {
        let mut h = OwnKeep {
            keep: keep.into(),
            question: q,
            print: "p".into(),
            until: i64::MAX,
            ..Default::default()
        };
        assert_eq!(
            reuse_own("/x", &mut h, 0, || Some("p".into())),
            Reuse::Ask,
            "{keep}/{q}"
        );
    }
    assert_eq!(failed_hold(None), 900_000);
    let held = Hit::Held(HeldKeep {
        number: 1,
        until: 5,
        hold: Some(900_000),
    });
    assert_eq!(failed_hold(Some(&held)), 1_800_000);
    let big = Hit::Held(HeldKeep {
        number: 1,
        until: 5,
        hold: Some(80_000_000),
    });
    assert_eq!(failed_hold(Some(&big)), 86_400_000);
    let mut v = Verdicts::default();
    v.put("/a", held);
    v.put("/b", big);
    let seen: std::collections::HashSet<String> = ["/a".to_string()].into();
    v.retain_seen(&seen);
    assert_eq!(v.len(), 1);
    assert!(v.get_mut("/a").is_some() && v.get_mut("/b").is_none());
}

#[test]
fn a_pass_can_report_changes_without_holding_their_paths() {
    let root = temp("callback");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("c")).unwrap();
    let (mut hot, mut rest) = (|| false, || {});
    let mut w = Walker::new();
    let mut seen = Vec::new();
    let p = w.pass_with(
        root.to_str().unwrap(),
        &mut calm(&mut hot, &mut rest),
        &mut |f| seen.push(f.to_string_lossy().into_owned()),
    );
    // Four folders are new, each reaches the callback, and the pass itself keeps no path for any of them.
    assert_eq!((p.folders, p.changed_count, seen.len()), (4, 4, 4));
    assert!(p.changed.is_empty());
    let again = w.pass_with(
        root.to_str().unwrap(),
        &mut calm(&mut hot, &mut rest),
        &mut |_| {},
    );
    assert_eq!((again.opened, again.changed_count), (0, 0));
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_plain_copy_is_keyed_by_the_top_level_names_of_a_known_repository() {
    let root = temp("copyof");
    let dir = root.join("copy");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("README.md"), "x").unwrap();
    fs::write(dir.join("extra.txt"), "x").unwrap();
    let names = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    // No remote branch; an empty branch; a missing `lib`; the first whose names are all there; a later match.
    let tops = vec![
        None,
        Some(vec![]),
        names(&["README.md", "lib"]),
        names(&["src", "README.md"]),
        names(&["src"]),
    ];
    assert_eq!(copy_of(&dir, &tops), Some(3));
    assert_eq!(copy_of(&dir, &tops[..3]), None);
    assert_eq!(copy_of(&root.join("missing"), &tops), None);
    assert_eq!(
        parse_top_names("src\nREADME.md\n"),
        vec!["src", "README.md"]
    );
    let dev = "refs/remotes/o/dev";
    assert_eq!(remote_ref("", "refs/remotes/o/dev\n").as_deref(), Some(dev));
    assert_eq!(remote_ref(&format!("{dev}\n"), "x").as_deref(), Some(dev));
    assert_eq!(remote_ref("\n", ""), None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_top_names_of_a_repository_are_kept_while_its_remote_branch_is_unchanged() {
    let root = temp("topstamp");
    let repo = root.join("r");
    let remotes = repo.join(".git/refs/remotes/origin");
    fs::create_dir_all(&remotes).unwrap();
    let mut memo = TopMemo::default();
    let asked = std::cell::Cell::new(0);
    let ask = |v: &[&str]| {
        asked.set(asked.get() + 1);
        Some(v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    };
    // No remote HEAD: no stamp, so git is asked every time.
    assert_eq!(top_stamp(&repo), None);
    assert!(memo.names(&repo, &mut || ask(&["a"])).is_some());
    assert!(memo.names(&repo, &mut || ask(&["a"])).is_some());
    assert_eq!(asked.get(), 2);
    // A remote HEAD that names a ref: stamped, and kept.
    fs::write(remotes.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
    fs::write(remotes.join("main"), "x").unwrap();
    let stamp = top_stamp(&repo).unwrap();
    assert!(stamp.starts_with("refs/remotes/origin/main|"));
    assert_eq!(
        memo.names(&repo, &mut || ask(&["src"])),
        Some(vec!["src".to_string()])
    );
    assert_eq!(
        memo.names(&repo, &mut || ask(&["other"])),
        Some(vec!["src".to_string()])
    );
    assert_eq!(asked.get(), 3);
    // The ref moves: asked again.
    fs::remove_file(remotes.join("main")).unwrap();
    assert_ne!(top_stamp(&repo).unwrap(), stamp);
    assert_eq!(
        memo.names(&repo, &mut || ask(&["new"])),
        Some(vec!["new".to_string()])
    );
    assert_eq!(asked.get(), 4);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_three_git_questions_are_asked_in_order_and_once_while_the_stamp_holds() {
    let root = temp("topgit");
    let repo = root.join("r");
    let remotes = repo.join(".git/refs/remotes/origin");
    fs::create_dir_all(&remotes).unwrap();
    fs::write(remotes.join("HEAD"), "ref: refs/remotes/origin/main\n").unwrap();
    fs::write(remotes.join("main"), "x").unwrap();
    let mut memo = TopMemo::default();
    let mut seen: Vec<String> = Vec::new();
    // No symbolic ref: the newest remote ref is used, then its tree is listed.
    let mut git = |a: &[&str]| {
        seen.push(a[0].to_string());
        match a[0] {
            "symbolic-ref" => String::new(),
            "for-each-ref" => "refs/remotes/o/dev".to_string(),
            _ => {
                assert_eq!(a[2], "refs/remotes/o/dev");
                "src\nREADME.md".to_string()
            }
        }
    };
    let names = remote_top_names(&repo, &mut memo, &mut git);
    assert_eq!(
        names,
        Some(vec!["src".to_string(), "README.md".to_string()])
    );
    // Kept: git is not asked again.
    assert_eq!(remote_top_names(&repo, &mut memo, &mut git), names);
    assert_eq!(seen, ["symbolic-ref", "for-each-ref", "ls-tree"]);
    // A git with no answer at all: no remote branch.
    let other = root.join("o");
    fs::create_dir_all(&other).unwrap();
    assert_eq!(
        remote_top_names(&other, &mut TopMemo::default(), &mut |_| String::new()),
        None
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plain_copies_are_found_by_real_path_and_a_known_repository_is_no_copy() {
    let root = temp("plaincopies");
    let repo = root.join("known");
    fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
    fs::write(
        repo.join(".git/refs/remotes/origin/HEAD"),
        "ref: refs/remotes/origin/main\n",
    )
    .unwrap();
    let copy = root.join("copy");
    fs::create_dir_all(copy.join("src")).unwrap();
    fs::write(copy.join("README.md"), "x").unwrap();
    let other = root.join("other");
    fs::create_dir_all(&other).unwrap();
    let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let plain = vec![s(&copy), s(&other), s(&repo), s(&root.join("gone"))];
    let mut asked = 0;
    let mut git = |_: &str, a: &[&str]| {
        asked += 1;
        match a[0] {
            "symbolic-ref" => "refs/remotes/origin/main".to_string(),
            _ => "src\nREADME.md".to_string(),
        }
    };
    let found = plain_copies(&plain, &[s(&repo)], &mut TopMemo::default(), &mut git);
    assert_eq!(found, vec![s(&fs::canonicalize(&copy).unwrap())]);
    assert_eq!(asked, 2);
    let _ = fs::remove_dir_all(&root);
}
