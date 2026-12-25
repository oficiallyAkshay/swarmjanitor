//! Measures the loop's cache rewrite: `cachekeep <cache.json> <found-file>` rewrites the Node engine's `cache.json` in
//! place with `rewrite_keeping`, keeping the verdicts of the paths in `<found-file>` (one path a line), then prints the
//! counts, the CPU time and the peak footprint. Trial program: it is not the engine.

use std::collections::HashSet;
use std::path::Path;
use swarmjanitor::cachefile::rewrite_keeping;
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(file), Some(list)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: cachekeep <cache.json> <found-file>");
        std::process::exit(2);
    };
    let Ok(text) = std::fs::read_to_string(list) else {
        eprintln!("cachekeep: cannot read {list}");
        std::process::exit(1);
    };
    let found: HashSet<String> = text.lines().map(String::from).collect();
    let Some(r) = rewrite_keeping(Path::new(file), &found) else {
        eprintln!("cachekeep: {file} is not a format 4 cache file");
        std::process::exit(1);
    };
    println!(
        "kept {} dropped {} total_cpu_ms {:.1} peak_rss_bytes {}",
        r.kept,
        r.dropped,
        cpu_ms(),
        peak_rss_bytes()
    );
}
