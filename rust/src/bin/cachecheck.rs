//! Measures the cache file: `cachecheck rewrite <file>` adds 50 verdicts to the cache at `<file>` through
//! `rewrite_verdicts`, one chunk at a time, and prints the CPU time and the peak footprint.
//! `cachecheck pick <file>` reads the cache at `<file>` keeping only the verdicts of 30 folders, as the loop keeps
//! only the repositories it found. `cachecheck <in> <out>` reads the Node engine's `cache.json` at `<in>` and writes the
//! same verdicts to `<out>` as format 4, then prints the counts, the CPU time and the peak footprint. Trial program:
//! it is not the engine and the engine loop never writes the file.

use std::path::Path;
use swarmjanitor::cache::Hit;
use swarmjanitor::cachefile::{
    read_verdicts, read_verdicts_where, rewrite_verdicts, write_verdicts, Changes,
};
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("pick") {
        return pick(&args);
    }
    if args.get(1).map(String::as_str) == Some("rewrite") {
        args.remove(1);
        return rewrite(&args);
    }
    let (Some(from), Some(to)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: cachecheck <in> <out>");
        std::process::exit(2);
    };
    let Some(verdicts) = read_verdicts(Path::new(from)) else {
        eprintln!("cachecheck: {from} is not a format 4 cache file");
        std::process::exit(1);
    };
    let read_ms = cpu_ms();
    if let Err(e) = write_verdicts(Path::new(to), &verdicts) {
        eprintln!("cachecheck: cannot write {to}: {e}");
        std::process::exit(1);
    }
    println!(
        "verdicts {} read_cpu_ms {:.1} total_cpu_ms {:.1} peak_rss_bytes {}",
        verdicts.len(),
        read_ms,
        cpu_ms(),
        peak_rss_bytes()
    );
}

fn rewrite(args: &[String]) {
    let Some(file) = args.get(1) else {
        eprintln!("usage: cachecheck rewrite <file>");
        std::process::exit(2);
    };
    let mut changes = Changes::new();
    for i in 0..50 {
        changes.insert(format!("/new/dir/n{i}"), Some(Hit::Look(9)));
    }
    if let Err(e) = rewrite_verdicts(std::path::Path::new(file), &changes) {
        eprintln!("cachecheck: cannot rewrite {file}: {e}");
        std::process::exit(1);
    }
    println!(
        "rewrite_cpu_ms {:.1} peak_rss_bytes {}",
        cpu_ms(),
        peak_rss_bytes()
    );
}

fn pick(args: &[String]) {
    let Some(file) = args.get(2) else {
        eprintln!("usage: cachecheck pick <file>");
        std::process::exit(2);
    };
    let wanted = |p: &str| (0..30).any(|i| p.starts_with(&format!("/w/p{i}/")));
    let Some(v) = read_verdicts_where(Path::new(file), wanted) else {
        eprintln!("cachecheck: {file} is not a format 4 cache file");
        std::process::exit(1);
    };
    println!(
        "kept {} cpu_ms {:.1} peak_rss_bytes {}",
        v.len(),
        cpu_ms(),
        peak_rss_bytes()
    );
}
