//! Measures the walk with the recorded keeps: `walkkeeps gen <root> <repos> <folders> <cache.json> <keeps>` makes a
//! tree of about `folders` folders holding `repos` git repositories two levels under `root` and a cache file with
//! `keeps` look keeps and one look-keep verdict for each repository; `walkkeeps run <root> <cache.json> <passes>` runs
//! the loop's walk (the folder pass, the repositories, the verdicts of those repositories only, the slow pass with the
//! look) `passes` times and prints the CPU time and footprint of each. Trial program: `run` reads only.

use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::cache::Hit;
use swarmjanitor::cachefile::{write_cache, Cache};
use swarmjanitor::json::Json;
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, WalkJob};
use swarmjanitor::{cpu_ms, footprint_bytes};

const RULES: &str = "[[],0]";

/// The look print the walk takes with no judge and these rules.
fn look() -> String {
    swarmjanitor::lookprint::look_print(false, false, Some(RULES), false)
}

fn gen(root: &str, repos: usize, folders: usize, file: &str, keeps: usize) {
    let per = (folders / repos.max(1)).max(1);
    let mut cache = Cache::default();
    let mut found = Vec::new();
    for i in 0..repos {
        let repo = PathBuf::from(root)
            .join(format!("group-{}", i % 30))
            .join(format!("repo-{i}"));
        // The loop judges linked worktrees: `repo` is one, of the repository `main/m<i>`.
        let admin = PathBuf::from(root).join(format!("main/m{i}/.git/worktrees/w"));
        std::fs::create_dir_all(&admin).expect("admin");
        std::fs::write(admin.join("gitdir"), format!("{}/.git\n", repo.display())).expect("gitdir");
        std::fs::create_dir_all(&repo).expect("repo");
        for j in 0..per.saturating_sub(2) {
            std::fs::create_dir_all(repo.join(format!("src/d{}/e{}", j / 8, j % 8))).expect("dir");
        }
        found.push(repo.to_string_lossy().into_owned());
    }
    let list = (0..keeps)
        .map(|i| {
            Json::Obj(vec![
                (
                    "look".into(),
                    Json::Str(if i % 2 == 0 {
                        look()
                    } else {
                        format!("old{i}")
                    }),
                ),
                ("verdict".into(), Json::Str("keep".into())),
                ("low".into(), Json::Bool(false)),
            ])
        })
        .collect();
    cache.head.push(("keeps".into(), Json::Arr(list)));
    for (i, p) in found.iter().enumerate() {
        cache
            .verdicts
            .put(p, Hit::Look(((i * 2) % keeps.max(1)) as u32));
    }
    write_cache(Path::new(file), &cache).expect("write cache");
    println!("gen repos {repos} per_repo {per} keeps {keeps}");
}

/// `turns` turns of the loop's own walk (`run_with` and a `WalkJob`, one walk each turn): the folder pass, the
/// repositories, the cache read a line at a time, the slow pass with the look. Gives the log text.
fn walk_turns(root: &str, file: &str, turns: u64) -> String {
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let mut rules = || RULES.to_string();
    let job = WalkJob {
        roots: vec![root.to_string()],
        every_turns: 1,
        cache_file: Some(PathBuf::from(file)),
        owns_cache: false,
        look: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: None,
        transcripts: None,
        ask: None,
        look_rules: Some(&mut rules),
        scratch_root: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(turns), Duration::ZERO, Some(job));
    String::from_utf8(log.into_inner()).unwrap_or_default()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("gen") if a.len() >= 7 => gen(
            &a[2],
            a[3].parse().unwrap(),
            a[4].parse().unwrap(),
            &a[5],
            a[6].parse().unwrap(),
        ),
        Some("run") if a.len() >= 5 => {
            let passes: u64 = a[4].parse().unwrap();
            let c0 = cpu_ms();
            let text = walk_turns(&a[2], &a[3], passes);
            let (now, peak) = footprint_bytes().unwrap_or((0, 0));
            for l in text.lines().filter(|l| l.contains("\"walk\"")) {
                println!("{l}");
            }
            println!(
                "passes {passes} cpu_ms {:.1} footprint {now} peak_footprint {peak}",
                cpu_ms() - c0
            );
        }
        _ => {
            eprintln!("usage: walkkeeps gen <root> <repos> <folders> <cache.json> <keeps> | run <root> <cache.json> <passes>");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_made_tree_is_answered_by_its_recorded_keeps() {
        let root = std::env::temp_dir().join(format!("walkkeeps-test-{}", std::process::id()));
        let file = root.join("cache.json");
        std::fs::create_dir_all(&root).unwrap();
        gen(
            root.join("tree").to_str().unwrap(),
            6,
            60,
            file.to_str().unwrap(),
            4,
        );
        let text = walk_turns(
            root.join("tree").to_str().unwrap(),
            file.to_str().unwrap(),
            1,
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert!(text.contains("\"candidates\":6"), "{text}");
        assert!(text.contains("\"cached\":6"), "{text}");
    }
}
