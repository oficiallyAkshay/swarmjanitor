//! Measures the reads of the loop's look on a Mac, one part for each run so `/usr/bin/time -l` gives that part's peak:
//! `lookreads floor`, `lookreads procs <all|orphan> <passes>`, `lookreads owners <passes>`,
//! `lookreads print <rules> <passes>`, `lookreads gen <file> <keeps> <verdicts>` and `lookreads keeps <file> <passes>`.
//! Each run prints one line with the CPU time (user plus system) and the footprint. Trial program: it reads only,
//! and `gen` writes the one synthetic cache file it is given.

use std::path::Path;
use swarmjanitor::cache::{Hit, OwnKeep};
use swarmjanitor::cachefile::{read_cache, write_cache, Cache};
use swarmjanitor::json::Json;
use swarmjanitor::lookprint::look_print;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::Item;
use swarmjanitor::readings::{orphan_of, processes_where};
use swarmjanitor::{cpu_ms, current_uid, footprint_bytes, peak_rss_bytes};

fn arg(args: &[String], i: usize) -> usize {
    args.get(i).and_then(|a| a.parse().ok()).unwrap_or(1)
}

fn done(part: &str, what: &str) {
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!(
        "{part} {what} cpu_ms {:.2} footprint {now} peak_footprint {peak} peak_rss {}",
        cpu_ms(),
        peak_rss_bytes()
    );
}

/// A cache with `keeps` look keeps in its first line and `verdicts` keeps of the item's own, made up.
fn synthetic(keeps: usize, verdicts: usize) -> Cache {
    let mut cache = Cache::default();
    let list = (0..keeps)
        .map(|i| {
            Json::Obj(vec![
                ("look".into(), Json::Str(format!("look{i:08}"))),
                ("rule".into(), Json::Str(format!("rule-{}", i % 40))),
                ("verdict".into(), Json::Str("keep".into())),
                ("low".into(), Json::Bool(i % 7 == 0)),
            ])
        })
        .collect();
    cache.head.push(("keeps".into(), Json::Arr(list)));
    for i in 0..verdicts {
        cache.verdicts.put(
            &format!("/scratch/dir-{}/item-{i}", i % 500),
            Hit::Own(OwnKeep {
                keep: "in use".into(),
                question: 3,
                print: format!("p{i:010}"),
                until: 1_700_000_000_000,
                extra: Vec::new(),
            }),
        );
    }
    cache
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let part = args.get(1).map_or("", String::as_str);
    match part {
        "floor" => done("floor", ""),
        "procs" => {
            let all = args.get(2).is_some_and(|a| a == "all");
            let uid = current_uid();
            let mut n = 0;
            for _ in 0..arg(&args, 3) {
                n = if all {
                    processes_where(&|_| true).len()
                } else {
                    processes_where(&orphan_of(uid)).len()
                };
            }
            done("procs", &format!("{} built {n}", args[2]));
        }
        "owners" => {
            let list = processes_where(&|_| true);
            let mut answered = 0;
            for _ in 0..arg(&args, 2) {
                let owner = ProcessOwner::new(&list);
                for p in &list {
                    let item = Item {
                        pid: Some(p.pid),
                        ..Item::default()
                    };
                    if owner.ask(&item).why().is_some() {
                        answered += 1;
                    }
                }
            }
            done(
                "owners",
                &format!("processes {} answered {answered}", list.len()),
            );
        }
        "print" => {
            let rules = format!(
                "[{}]",
                (0..arg(&args, 2))
                    .map(|i| format!(
                        "{{\"name\":\"rule-{i}\",\"kind\":\"folder\",\"match\":\"scratch-{i}\"}}"
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let mut p = String::new();
            for _ in 0..arg(&args, 3) {
                p = look_print(true, true, Some(&rules), false);
            }
            done("print", &format!("rules_bytes {} print {p}", rules.len()));
        }
        "gen" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads gen <file> <keeps> <verdicts>");
                std::process::exit(2);
            };
            let (keeps, verdicts) = (arg(&args, 3), arg(&args, 4));
            let cache = synthetic(keeps, verdicts);
            write_cache(Path::new(file), &cache).expect("write");
            println!("gen keeps {keeps} verdicts {verdicts}");
        }
        "keeps" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads keeps <file> <passes>");
                std::process::exit(2);
            };
            let (mut k, mut v) = (0, 0);
            for _ in 0..arg(&args, 3) {
                let Some(cache) = read_cache(Path::new(file)) else {
                    eprintln!("lookreads: {file} is not a format 4 cache file");
                    std::process::exit(1);
                };
                k = cache.keeps().len();
                v = cache.verdicts.len();
            }
            done("keeps", &format!("keeps {k} verdicts {v}"));
        }
        _ => {
            eprintln!("usage: lookreads floor|procs|owners|print|gen|keeps");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_cache_reads_back_with_its_keeps_and_verdicts() {
        let dir = std::env::temp_dir().join(format!("lookreads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache.json");
        write_cache(&file, &synthetic(30, 250)).unwrap();
        let back = read_cache(&file).unwrap();
        assert_eq!((back.keeps().len(), back.verdicts.len()), (30, 250));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
