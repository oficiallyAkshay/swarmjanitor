//! Measures the cache file: `cachecheck <in> <out>` reads the Node engine's `cache.json` at `<in>` and writes the same
//! cache to `<out>` as format 4, then prints the counts, the CPU time and the peak footprint. Trial program: it is not
//! the engine.

use std::path::Path;
use swarmjanitor::cachefile::{read_cache, write_cache};
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(from), Some(to)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: cachecheck <in> <out>");
        std::process::exit(2);
    };
    let Some(cache) = read_cache(Path::new(from)) else {
        eprintln!("cachecheck: {from} is not a format 4 cache file");
        std::process::exit(1);
    };
    let read_ms = cpu_ms();
    if let Err(e) = write_cache(Path::new(to), &cache) {
        eprintln!("cachecheck: cannot write {to}: {e}");
        std::process::exit(1);
    }
    println!(
        "verdicts {} keeps {} read_cpu_ms {:.1} total_cpu_ms {:.1} peak_rss_bytes {}",
        cache.verdicts.len(),
        cache.keeps().len(),
        read_ms,
        cpu_ms(),
        peak_rss_bytes()
    );
}
