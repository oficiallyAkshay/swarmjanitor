//! Measures the cache rewrite: `cacherw <cache file> <found list> <load|rewrite>` reads the list of found paths (one
//! for each line) into a set, then, for `rewrite`, runs `cachefile::rewrite_keeping` on the file. `load` stops after
//! the set, so the difference of the two runs is the cost of the rewrite. Trial program: it is not the engine.

use std::collections::HashSet;
use std::path::Path;
use swarmjanitor::cachefile::rewrite_keeping;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 4 {
        eprintln!("usage: cacherw <cache file> <found list> <load|rewrite>");
        std::process::exit(2);
    }
    let found: HashSet<String> = std::fs::read_to_string(&a[2])
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    if a[3] == "rewrite" {
        let r = rewrite_keeping(Path::new(&a[1]), &found);
        println!("{r:?}");
    }
    println!(
        "found {} peak_rss_bytes {}",
        found.len(),
        swarmjanitor::peak_rss_bytes()
    );
}
