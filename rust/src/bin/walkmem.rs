//! Measures the memory of one loop walk over many repositories, one part for each run so `/usr/bin/time -l` gives its
//! peak: `walkmem gen <root> <n> <cache>` makes `n` made-up repositories (`<root>/r<i>/.git`) and a cache file that
//! holds a kept verdict of its own for each; `walkmem walk <root> <cache|-> <none|count|real>` runs one walk with that
//! cache (`-` for none) and a judge that is absent, counts what it is asked, or is the loop's own look. Prints the
//! walk line and the footprint. Trial program: it writes only what `gen` is given and never removes a folder.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use swarmjanitor::log::Log;
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::{run_with, Judge, WalkJob};
use swarmjanitor::types::Verdict;
use swarmjanitor::{cpu_ms, current_uid, footprint_bytes, peak_rss_bytes};

struct Counting(u64);

impl Judge for Counting {
    fn begin(&mut self) {}
    fn ask(&mut self, _path: &str) -> Verdict {
        self.0 += 1;
        Verdict::keep("counted")
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("gen") if a.len() == 5 => gen(&a[2], a[3].parse().unwrap_or(0), &a[4]),
        Some("walk") if a.len() == 5 => walk(&a[2], &a[3], &a[4]),
        _ => {
            eprintln!("usage: walkmem gen <root> <n> <cache> | walkmem walk <root> <cache|-> <none|count|real>");
            std::process::exit(2);
        }
    }
}

fn gen(root: &str, n: usize, cache: &str) {
    for i in 0..n {
        fs::create_dir_all(format!("{root}/r{i}/.git")).unwrap();
    }
    let mut by_parent = String::from("{\"format\":4}");
    for start in (0..n).step_by(1000) {
        let body: Vec<String> = (start..(start + 1000).min(n))
            .map(|i| format!("\"r{i}\":{{\"keep\":\"protected branch\",\"print\":\"p{i}\",\"until\":9000000000000000}}"))
            .collect();
        by_parent.push_str(&format!("\n{{\"{root}\":{{{}}}}}", body.join(",")));
    }
    fs::File::create(cache)
        .unwrap()
        .write_all(by_parent.as_bytes())
        .unwrap();
    println!("made {n} repositories");
}

fn walk(root: &str, cache: &str, judge: &str) {
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let mut counting = Counting(0);
    let home = std::env::var("HOME").unwrap_or_default();
    let mut real = Judging::new(
        SessionPaths::under(&home),
        std::env::var("CLAUDE_CONFIG_DIR").ok(),
        current_uid(),
        None,
    );
    let judge: Option<&mut dyn Judge> = match judge {
        "count" => Some(&mut counting),
        "real" => Some(&mut real),
        _ => None,
    };
    let job = WalkJob {
        roots: vec![root.to_string()],
        top_names: None,
        every_turns: 1,
        cache_file: (cache != "-").then(|| PathBuf::from(cache)),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: None,
        owns_cache: false,
        judge,
        transcripts: None,
        ask: None,
        look_rules: None,
        scratch_root: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    if let Some(l) = text.lines().find(|l| l.contains("\"walk\"")) {
        println!("{l}");
    }
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!(
        "cpu_ms {:.2} footprint {now} peak_footprint {peak} peak_rss {}",
        cpu_ms(),
        peak_rss_bytes()
    );
}
