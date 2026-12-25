//! Measures the walk with the recorded keeps: `walkkeeps gen <root> <repos> <folders> <cache.json> <keeps>` makes a
//! tree of about `folders` folders holding `repos` git repositories two levels under `root` and a cache file with
//! `keeps` look keeps and one look-keep verdict for each repository; `walkkeeps run <root> <cache.json> <passes>` runs
//! the loop's walk (the folder pass, the repositories, the verdicts of those repositories only, the slow pass with the
//! look) `passes` times and prints the CPU time and footprint of each. Trial program: `run` reads only.

use std::path::{Path, PathBuf};
use swarmjanitor::cache::Hit;
use swarmjanitor::cachefile::{read_cache_for, write_cache, Cache};
use swarmjanitor::find::find_code_repos;
use swarmjanitor::json::Json;
use swarmjanitor::slow::{slow_pass_with, Candidate, Look};
use swarmjanitor::walk::{Pacer, Walker};
use swarmjanitor::{cpu_ms, footprint_bytes};

const LOOK: &str = "look-now";

fn gen(root: &str, repos: usize, folders: usize, file: &str, keeps: usize) {
    let per = (folders / repos.max(1)).max(1);
    let mut cache = Cache::default();
    let mut found = Vec::new();
    for i in 0..repos {
        let repo = PathBuf::from(root)
            .join(format!("group-{}", i % 30))
            .join(format!("repo-{i}"));
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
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
                        LOOK.into()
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

/// One walk of the loop: the folder pass, the repositories, the verdicts of their parent folders, the slow pass with
/// the look. Gives folders, repositories, keeps, cached and asked.
fn one_pass(
    walker: &mut Walker,
    roots: &[String],
    file: &str,
) -> (usize, usize, usize, usize, usize) {
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut folders = 0;
    for r in roots {
        folders += walker.pass_with(r, &mut pacer, &mut |_| {}).folders;
    }
    let repos = find_code_repos(roots);
    let dirs: Vec<String> = repos
        .found
        .iter()
        .filter_map(|p| {
            Path::new(p)
                .parent()
                .map(|d| d.to_string_lossy().into_owned())
        })
        .collect();
    let cache = read_cache_for(Path::new(file), &dirs).expect("cache");
    let keeps = cache.keeps();
    let mut verdicts = cache.verdicts;
    let rule_of = |_: &str| None;
    let look = Look {
        look: LOOK,
        keeps: &keeps,
        low: false,
        rule_of: &rule_of,
    };
    let cands = repos.found.iter().map(|p| Candidate {
        path: p.clone(),
        print: Box::new(|| None),
    });
    let s = slow_pass_with(cands, &mut verdicts, 0, &mut pacer, Some(&look));
    (folders, repos.found.len(), keeps.len(), s.cached, s.checked)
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
            let (root, file) = (a[2].clone(), a[3].clone());
            let passes: usize = a[4].parse().unwrap();
            let roots = vec![root];
            let mut walker = Walker::new();
            for n in 0..passes {
                let c0 = cpu_ms();
                let (folders, repos, keeps, cached, asked) = one_pass(&mut walker, &roots, &file);
                let (now, peak) = footprint_bytes().unwrap_or((0, 0));
                println!(
                    "pass {n} folders {folders} repos {} keeps {} cached {} asked {} cpu_ms {:.1} total_cpu_ms {:.1} footprint {now} peak_footprint {peak}",
                    repos, keeps, cached, asked, cpu_ms() - c0, cpu_ms()
                );
            }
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
        let mut w = Walker::new();
        let roots = vec![root.join("tree").to_string_lossy().into_owned()];
        let (folders, repos, keeps, cached, asked) =
            one_pass(&mut w, &roots, file.to_str().unwrap());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((repos, keeps, cached, asked), (6, 4, 6, 0));
        assert!(folders >= 60);
    }
}
