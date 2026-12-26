//! The module-caches rule, ported from `src/rules/module-caches.mjs` and the `moduleCache` checks of `src/judge.mjs`.

use std::fs;
use std::path::PathBuf;

use swarmjanitor::foldrules::{find_module_caches, judge_module_cache, FOLDER_PORTED};
use swarmjanitor::judge::Look;
use swarmjanitor::lookprint::sha256;
use swarmjanitor::rulejudge::not_ported;
use swarmjanitor::types::Verdict;

fn scene(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("sj-modcache-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let listed = root.join("listed");
    let repo = root.join("repo");
    fs::create_dir_all(&listed).unwrap();
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("package-lock.json"), b"{\"lock\":1}").unwrap();
    (
        root.canonicalize().unwrap(),
        listed.canonicalize().unwrap(),
        repo.canonicalize().unwrap(),
    )
}

fn cache(listed: &std::path::Path, name: &str) -> String {
    let p = listed.join(name);
    fs::create_dir_all(p.join("node_modules/pkg")).unwrap();
    fs::write(p.join("node_modules/pkg/index.js"), b"x").unwrap();
    p.to_string_lossy().to_string()
}

fn quiet() -> Look {
    Look {
        read: true,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        ..Look::default()
    }
}

fn found(
    listed: &std::path::Path,
    repo: &std::path::Path,
) -> Vec<swarmjanitor::foldrules::ModuleCache> {
    find_module_caches(
        &[listed.to_string_lossy().to_string()],
        &[repo.to_string_lossy().to_string()],
    )
}

#[test]
fn an_unused_hash_named_cache_goes_and_each_use_keeps_it() {
    let (root, listed, repo) = scene("a");
    let gone = cache(&listed, "dddddddd33333333");
    let linked = cache(&listed, "abcdef0123456789");
    std::os::unix::fs::symlink(format!("{linked}/node_modules"), repo.join("node_modules"))
        .unwrap();
    let hex: String = sha256(b"{\"lock\":1}")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let named = cache(&listed, &hex[..16]);
    let busy = cache(&listed, "bbbbbbbb11111111");
    let open = cache(&listed, "cccccccc22222222");
    let mut l = quiet();
    l.cwds = Some(vec![busy.clone()]);
    l.open_paths = Some(vec![format!("{open}/node_modules/pkg/index.js")]);
    let all = found(&listed, &repo);
    assert_eq!(all.len(), 5);
    let v = |p: &str| judge_module_cache(all.iter().find(|c| c.path == p).unwrap(), &l);
    assert!(matches!(v(&gone), Verdict::Remove(_)), "{:?}", v(&gone));
    assert_eq!(v(&linked), Verdict::keep("a repository links to it"));
    assert_eq!(
        v(&named),
        Verdict::keep("a repository's lockfile hash needs it")
    );
    assert_eq!(v(&busy), Verdict::keep("in use, or an install runs in it"));
    assert_eq!(v(&open), Verdict::keep("in use, or an install runs in it"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_unread_list_keeps_and_nothing_listed_finds_nothing() {
    let (root, listed, repo) = scene("b");
    cache(&listed, "dddddddd33333333");
    fs::create_dir_all(listed.join("notahash/node_modules")).unwrap();
    fs::create_dir_all(listed.join("eeeeeeee44444444")).unwrap();
    let all = found(&listed, &repo);
    assert_eq!(all.len(), 1, "only a hash name with a node_modules inside");
    let mut l = quiet();
    l.open_paths = None;
    assert!(judge_module_cache(&all[0], &l).is_keep());
    l = quiet();
    l.cwds = None;
    assert!(judge_module_cache(&all[0], &l).is_keep());
    l = quiet();
    l.read = false;
    assert!(judge_module_cache(&all[0], &l).is_keep());
    // no repository visited, nothing listed, a link as the listed folder
    assert!(find_module_caches(&[listed.to_string_lossy().to_string()], &[]).is_empty());
    assert!(find_module_caches(&[], &[repo.to_string_lossy().to_string()]).is_empty());
    let link = root.join("lnk");
    std::os::unix::fs::symlink(&listed, &link).unwrap();
    assert!(find_module_caches(
        &[link.to_string_lossy().to_string()],
        &[repo.to_string_lossy().to_string()]
    )
    .is_empty());
    // a cache that became a link is kept
    let mut swapped = all[0].clone();
    swapped.path = link.to_string_lossy().to_string();
    assert!(judge_module_cache(&swapped, &quiet()).is_keep());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn module_caches_is_no_longer_named_as_not_ported() {
    assert!(FOLDER_PORTED.contains(&"module-caches"));
    assert!(!not_ported().contains(&"module-caches"));
}
