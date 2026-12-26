//! The five repository folder rules, ported from `src/worktrees-find.mjs` and the judge kinds `worktree`,
//! `rebuildable`, `scratch` and `plainCopy`: the finders over a made-up repository layout, and the judges' keeps and
//! their one remove each. No git program runs: what only git can say is given as `GitFacts`.

use std::fs;
use std::path::PathBuf;

use swarmjanitor::foldrules::FOLDER_PORTED;
use swarmjanitor::judge::Look;
use swarmjanitor::repofolders::*;
use swarmjanitor::rulejudge::not_ported;
use swarmjanitor::types::{GitAnswer, OwnerAnswer};

const FIVE: [&str; 5] = [
    "idle-node-modules",
    "rebuildable-folders",
    "session-scratch",
    "worktrees",
    "plain-copies",
];

#[test]
fn the_five_rules_are_no_longer_named_as_not_ported() {
    for n in FIVE {
        assert!(FOLDER_PORTED.contains(&n), "{n}");
        assert!(!not_ported().contains(&n), "{n}");
    }
}

struct World {
    root: PathBuf,
    home: String,
    repo: String,
    wt: String,
    registry: String,
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("sj-rf-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let root = {
        fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    };
    let repo = root.join("code/app");
    let admin = repo.join(".git/worktrees/w1");
    let wt = repo.join(".claude/worktrees/w1");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
    fs::create_dir_all(&wt).unwrap();
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        repo.join(".git/refs/remotes/origin/HEAD"),
        "ref: refs/remotes/origin/trunk\n",
    )
    .unwrap();
    fs::write(admin.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    fs::write(admin.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    let registry = root.join("registry.json");
    fs::write(
        &registry,
        format!(
            r#"{{"schemaVersion":2,"worktrees":{{"a":{{"baseRepo":"{}","path":"{}"}}}}}}"#,
            repo.display(),
            wt.display()
        ),
    )
    .unwrap();
    World {
        home: root.to_string_lossy().to_string(),
        repo: repo.to_string_lossy().to_string(),
        wt: wt.to_string_lossy().to_string(),
        registry: registry.to_string_lossy().to_string(),
        root,
    }
}

fn look() -> Look {
    Look {
        read: true,
        now_ms: 4_000_000_000_000,
        boot_ms: 0,
        idle_days: 7,
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    }
}

fn over() -> OwnerAnswer {
    OwnerAnswer::Over { who: "s".into() }
}

fn clean() -> GitFacts {
    GitFacts {
        clean: Some(true),
        head_held: Some(true),
        ignored: Some(true),
        tracked: Some(false),
        files_committed: Some(true),
        pushed_commit: Some("0123456789abcdef".into()),
    }
}

#[test]
fn the_scan_reads_records_and_the_default_branch_from_the_git_folder() {
    let w = world("scan");
    let scan = scan_repos(&w.registry, Some(vec![]), &w.home);
    assert!(scan.ok);
    assert_eq!(scan.repos.len(), 1);
    let r = &scan.repos[0];
    assert_eq!(r.default_branch.as_deref(), Some("trunk"));
    assert!(r.protected_branches.contains(&"trunk".to_string()));
    assert_eq!(r.records.len(), 2);
    assert_eq!(r.records[1].branch.as_deref(), Some("feature"));
    let copies = linked_copies(&scan, false);
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].path, w.wt);
    // A registry that cannot be read finds nothing.
    assert!(!scan_repos(&format!("{}/nope", w.home), None, &w.home).ok);
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn the_code_repo_walk_finds_repos_and_plain_folders_and_refuses_bad_roots() {
    let w = world("code");
    fs::create_dir_all(w.root.join("code/loose/src")).unwrap();
    let got = find_code_repos(&[format!("{}/code", w.home), format!("{}/missing", w.home)]);
    assert_eq!(got.found, vec![w.repo.clone()]);
    assert!(got.plain.iter().any(|p| p.ends_with("/loose")));
    assert_eq!(got.refused.len(), 1);
    assert_eq!(roots_of("none"), Some(vec![]));
    assert_eq!(roots_of(""), None);
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_worktree_goes_only_when_every_check_holds() {
    let w = world("wt");
    let scan = scan_repos(&w.registry, Some(vec![]), &w.home);
    let c = linked_copies(&scan, false).remove(0);
    let l = look();
    assert!(matches!(
        judge_worktree(&c, &over(), &clean(), &l),
        swarmjanitor::types::Verdict::Remove(_)
    ));
    // git could not say whether it is clean
    let mut g = clean();
    g.clean = None;
    assert!(judge_worktree(&c, &over(), &g, &l).is_keep());
    // a live session, or unread session records
    assert!(judge_worktree(&c, &OwnerAnswer::Mine { who: "s".into() }, &clean(), &l).is_keep());
    let mut unread = look();
    unread.owners_readable = false;
    assert!(judge_worktree(&c, &over(), &clean(), &unread).is_keep());
    // a process inside
    let mut busy = look();
    busy.cwds = Some(vec![w.wt.clone()]);
    assert!(judge_worktree(&c, &over(), &clean(), &busy).is_keep());
    // a half-done rebase
    let admin = format!("{}/.git/worktrees/w1/rebase-merge", w.repo);
    fs::create_dir_all(&admin).unwrap();
    assert!(judge_worktree(&c, &over(), &clean(), &l).is_keep());
    // a look nobody took
    assert!(judge_worktree(&c, &over(), &clean(), &Look::default()).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_rebuildable_folder_needs_git_to_say_ignored_untracked_and_clean() {
    let w = world("rb");
    fs::create_dir_all(format!("{}/node_modules", w.wt)).unwrap();
    fs::write(format!("{}/package.json", w.wt), "{}").unwrap();
    fs::write(format!("{}/package-lock.json", w.wt), "{}").unwrap();
    let scan = scan_repos(&w.registry, Some(vec![]), &w.home);
    let all = rebuildable_folders(&scan, &["node_modules", ".build"]);
    assert_eq!(all.len(), 1);
    assert!(all[0].owned);
    let mut busy_free = look();
    // The checkout changed just now (the files were written), so it is not idle: git's facts decide.
    busy_free.now_ms = 0;
    assert!(matches!(
        judge_rebuildable_folder(&all[0], &clean(), &busy_free),
        swarmjanitor::types::Verdict::Remove(_)
    ));
    assert!(judge_idle_node_modules(&all[0], &clean(), &busy_free).is_keep());
    let mut g = clean();
    g.ignored = None;
    assert!(judge_rebuildable_folder(&all[0], &g, &busy_free).is_keep());
    let mut g = clean();
    g.tracked = Some(true);
    assert!(judge_rebuildable_folder(&all[0], &g, &busy_free).is_keep());
    // Long after the changes, the checkout is idle: idle-node-modules takes it and rebuildable-folders leaves it.
    let idle = look();
    assert!(matches!(
        judge_idle_node_modules(&all[0], &clean(), &idle),
        swarmjanitor::types::Verdict::Remove(_)
    ));
    assert!(judge_rebuildable_folder(&all[0], &clean(), &idle).is_keep());
    // open files unread keep it
    let mut unread = look();
    unread.open_paths = None;
    assert!(judge_idle_node_modules(&all[0], &clean(), &unread).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn scratch_folders_are_found_by_group_and_kept_while_a_git_copy_may_hold_work() {
    let w = world("sc");
    let sc = w.root.join("scratch");
    fs::create_dir_all(sc.join("-Users-a-b/sess1")).unwrap();
    fs::create_dir_all(sc.join("s/short1")).unwrap();
    fs::create_dir_all(sc.join("other/skip")).unwrap();
    let got = scratch_candidates(&sc.to_string_lossy());
    let names: Vec<&str> = got.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(names, vec!["sess1", "short1"]);
    let l = look();
    assert!(matches!(
        judge_scratch(&got[0], &over(), GitAnswer::NotARepo, &l),
        swarmjanitor::types::Verdict::Remove(_)
    ));
    assert!(judge_scratch(&got[0], &over(), GitAnswer::Unknown, &l).is_keep());
    assert!(judge_scratch(&got[0], &over(), GitAnswer::Dirty, &l).is_keep());
    assert!(judge_scratch(&got[0], &OwnerAnswer::Unknown, GitAnswer::NotARepo, &l).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_plain_copy_is_a_folder_holding_every_top_name_of_a_known_repo() {
    let w = world("pc");
    fs::create_dir_all(w.root.join("code/copy/src")).unwrap();
    fs::write(w.root.join("code/copy/README.md"), "x").unwrap();
    fs::create_dir_all(w.root.join("code/other")).unwrap();
    let scan = scan_repos(&w.registry, Some(vec![format!("{}/code", w.home)]), &w.home);
    let mut tops = |_: &str| Some(vec!["src".to_string(), "README.md".to_string()]);
    let found = plain_copies(&scan, &mut tops);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "copy");
    let l = look();
    assert!(matches!(
        judge_plain_copy(&found[0], &over(), &clean(), &l),
        swarmjanitor::types::Verdict::Remove(_)
    ));
    let mut g = clean();
    g.pushed_commit = None;
    assert!(judge_plain_copy(&found[0], &over(), &g, &l).is_keep());
    // a link out of the folder keeps it
    std::os::unix::fs::symlink("/etc", w.root.join("code/copy/out")).unwrap();
    assert!(judge_plain_copy(&found[0], &over(), &clean(), &l).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}
