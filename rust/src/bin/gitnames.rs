//! Measures the git folder reader: `gitnames <repo> <reads> [fresh]` reads the top-level names of the remote default
//! branch of each repository listed in the file `<repo>` (one path a line), `<reads>` times in one process, and prints
//! the number of names read and the time spent. With `fresh` every read starts from a new `TopMemo` (a cold read of the
//! objects); without it the memo answers the repeat reads from the file times. Read with `/usr/bin/time -l`. Trial
//! program: it is not the engine.

use std::time::Instant;
use swarmjanitor::gitobj::TopMemo;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(list), Some(reads)) = (
        args.get(1),
        args.get(2).and_then(|n| n.parse::<usize>().ok()),
    ) else {
        eprintln!("usage: gitnames <list file> <reads> [fresh]");
        std::process::exit(2);
    };
    let fresh = args.get(3).is_some_and(|a| a == "fresh");
    let text = std::fs::read_to_string(list).unwrap_or_default();
    let repos: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let mut memo = TopMemo::default();
    let (mut names, mut none) = (0usize, 0usize);
    let start = Instant::now();
    for _ in 0..reads {
        if fresh {
            memo = TopMemo::default();
        }
        for r in &repos {
            match memo.names(r) {
                Some(v) => names += v.len(),
                None => none += 1,
            }
        }
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "repos {} reads {} names {} unreadable {} wall_ms {:.2}",
        repos.len(),
        reads,
        names,
        none,
        ms
    );
}
