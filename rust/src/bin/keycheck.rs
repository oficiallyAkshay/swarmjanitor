//! Counts how many verdicts of a Node `cache.json` the loop's keys reach: `keycheck <cache.json> <scratch-root> <root>...`
//! finds the repositories under the roots, takes the keys the loop asks the cache about (linked worktrees of each
//! repository and the session scratch folders) and prints the verdicts the cache holds, the keys that have one, and
//! the verdicts no key reaches. Counts only, no path. Trial program: it is not the engine.

use std::collections::HashSet;
use std::path::Path;
use swarmjanitor::cachefile::read_verdicts;
use swarmjanitor::find::{find_code_repos, linked_worktrees, scratch_candidates};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: keycheck <cache.json> <scratch-root> <root>...");
        std::process::exit(2);
    }
    let Some(verdicts) = read_verdicts(Path::new(&args[1])) else {
        eprintln!("keycheck: {} is not a format 4 cache file", args[1]);
        std::process::exit(1);
    };
    let roots: Vec<String> = args[3..].to_vec();
    let repos = find_code_repos(&roots);
    let worktrees: Vec<String> = repos
        .found
        .iter()
        .flat_map(|r| linked_worktrees(r))
        .collect();
    let scratch = scratch_candidates(&args[2]);
    let keys: HashSet<&String> = worktrees.iter().chain(scratch.iter()).collect();
    let reached = |v: &[String]| v.iter().filter(|k| verdicts.contains(k)).count();
    let reached_all = keys.iter().filter(|k| verdicts.contains(k)).count();
    let unreached = verdicts.iter().filter(|(k, _)| !keys.contains(k)).count();
    // The shape of the verdicts no key reaches, by a marker in the path (a count for each, never a path).
    let (mut in_worktrees, mut in_scratch, mut other) = (0, 0, 0);
    let mut buckets: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (k, _) in verdicts.iter().filter(|(k, _)| !keys.contains(k)) {
        if k.contains("/.claude/worktrees/") {
            in_worktrees += 1;
        } else if k.starts_with(args[2].as_str()) {
            in_scratch += 1;
        } else {
            other += 1;
            let home = std::env::var("HOME").unwrap_or_default();
            let rest = k.strip_prefix(home.as_str()).unwrap_or(k);
            let seg: Vec<&str> = rest.split('/').take(3).collect();
            *buckets.entry(seg.join("/")).or_insert(0usize) += 1;
        }
    }
    let mut top: Vec<_> = buckets.into_iter().collect();
    top.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (name, n) in top.iter().take(8) {
        println!("other bucket {name}: {n}");
    }
    println!(
        "verdicts {} repos {} worktree_keys {} (cached {}) scratch_keys {} (cached {}) keys_cached {} verdicts_unreached {}",
        verdicts.len(),
        repos.found.len(),
        worktrees.len(),
        reached(&worktrees),
        scratch.len(),
        reached(&scratch),
        reached_all,
        unreached
    );
    println!("unreached: worktree_shaped {in_worktrees} scratch_shaped {in_scratch} other {other}");
}
