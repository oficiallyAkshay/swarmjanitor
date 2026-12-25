//! Measures the loop's look reads: `readcheck <cache.json> <paths-file>` reads the head, then only the verdicts of
//! the paths listed in `<paths-file>` (one path on each line), and prints the counts, the CPU time and the peak
//! footprint. Trial program: it is not the engine.

use std::collections::HashSet;
use std::path::Path;
use swarmjanitor::cachefile::{read_cache_for, read_head};
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(file), Some(list)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: readcheck <cache.json> <paths-file>");
        std::process::exit(2);
    };
    let Ok(text) = std::fs::read_to_string(list) else {
        eprintln!("readcheck: cannot read {list}");
        std::process::exit(1);
    };
    let wanted: HashSet<String> = text
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let Some(head) = read_head(Path::new(file)) else {
        eprintln!("readcheck: {file} is not a format 4 cache file");
        std::process::exit(1);
    };
    let head_ms = cpu_ms();
    let Some(cache) = read_cache_for(Path::new(file), &wanted) else {
        eprintln!("readcheck: {file} is not a format 4 cache file");
        std::process::exit(1);
    };
    println!(
        "wanted {} head_fields {} verdicts {} keeps {} head_cpu_ms {:.1} total_cpu_ms {:.1} peak_rss_bytes {}",
        wanted.len(),
        head.len(),
        cache.verdicts.len(),
        cache.keeps().len(),
        head_ms,
        cpu_ms(),
        peak_rss_bytes()
    );
}
