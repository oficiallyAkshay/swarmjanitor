//! Measures how the loop keys the repositories it finds against the Node engine's `cache.json`:
//! `keycheck <cache.json> <root>...` finds the repositories under the roots as the loop does and takes their linked worktrees as its candidates, then counts how many have
//! a verdict under the same path, by kind of verdict (and, for an own keep, whether its stored print equals the folder's print now), and prints a sample of the paths with none. Reads only. Trial
//! program: it is not the engine.

use std::path::Path;
use swarmjanitor::cache::Hit;
use swarmjanitor::cachefile::read_verdicts;
use swarmjanitor::find::{find_code_repos, linked_worktrees, plain_copies};
use swarmjanitor::lookread::folder_print;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(file) = args.get(1) else {
        eprintln!("usage: keycheck <cache.json> <root>...");
        std::process::exit(2);
    };
    let Some(mut verdicts) = read_verdicts(Path::new(file)) else {
        eprintln!("keycheck: {file} is not a format 4 cache file");
        std::process::exit(1);
    };
    let repos = find_code_repos(&args[2..]);
    let mut candidates = linked_worktrees(&repos.found);
    // A plain copy is keyed as Node keys it: by its real path, when its names hold every top-level name of a known
    // repository's remote default branch (read from the .git folder; no program starts).
    let mut memo = swarmjanitor::gitobj::TopMemo::default();
    let mut top = |r: &str| memo.names(r);
    let plain = plain_copies(&repos.plain, &repos.found, &mut top);
    let plain_count = plain.len();
    candidates.extend(plain);
    let (mut own, mut held, mut look, mut none) = (0, 0, 0, 0);
    // Own keeps whose stored print equals the print read now, and those a later `until` holds with no print read.
    let (mut same, mut waiting) = (0, 0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let mut missing = Vec::new();
    for p in &candidates {
        match verdicts.get_mut(p) {
            Some(Hit::Own(k)) => {
                own += 1;
                same += usize::from(folder_print(p).as_deref() == Some(k.print.as_str()));
                waiting += usize::from(k.until > now);
            }
            Some(Hit::Held(_)) => held += 1,
            Some(Hit::Look(_)) => look += 1,
            None => {
                none += 1;
                missing.push(p.as_str());
            }
        }
    }
    println!(
        "found {} (plain {plain_count}) verdicts {} own {own} held {held} look {look} none {none} printSame {same} untilAhead {waiting}",
        candidates.len(),
        verdicts.len()
    );
    for p in missing.iter().take(5) {
        println!("none: {}", p.rsplit('/').next().unwrap_or(""));
    }
}
