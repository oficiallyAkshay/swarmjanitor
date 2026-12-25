//! Measures the cache rewrite: `cacherw <cache file> <found list> <load|rewrite>` reads the list of found paths (one
//! for each line) into a set, then, for `rewrite`, runs `cachefile::rewrite_keeping` on the file. `load` stops after
//! the set, so the difference of the two runs is the cost of the rewrite. Trial program: it is not the engine.

use std::io::BufRead;
use std::path::Path;
use swarmjanitor::cachefile::{rewrite_keeping, FoundHashes};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 4 {
        eprintln!("usage: cacherw <cache file> <found list> <load|rewrite>");
        std::process::exit(2);
    }
    // A line at a time: the whole list as one string would add its own 1.2 MB to the footprint at 30,000 paths.
    let list = std::io::BufReader::new(std::fs::File::open(&a[2]).unwrap());
    let found = FoundHashes::from_paths(list.lines().map(|l| l.unwrap()));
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
