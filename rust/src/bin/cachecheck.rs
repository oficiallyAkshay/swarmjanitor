//! Measures the cache file: `cachecheck <in> <out> [prefix]` rewrites the Node engine's `cache.json` at `<in>` into
//! `<out>` as format 4 a line at a time, keeping only the verdicts under `prefix` (all when none is given), then
//! prints the count, the CPU time and the peak footprint. Trial program: it is not the engine.

use std::path::Path;
use swarmjanitor::cachefile::rewrite_cache;
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(from), Some(to)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: cachecheck <in> <out> [prefix]");
        std::process::exit(2);
    };
    let prefix = args.get(3).map(String::as_str).unwrap_or("");
    let kept = match rewrite_cache(Path::new(from), Path::new(to), &mut |p| {
        p.starts_with(prefix)
    }) {
        Ok(Some(kept)) => kept,
        Ok(None) => {
            eprintln!("cachecheck: {from} is not a format 4 cache file");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("cachecheck: cannot write {to}: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "verdicts {kept} total_cpu_ms {:.1} peak_rss_bytes {}",
        cpu_ms(),
        peak_rss_bytes()
    );
}
