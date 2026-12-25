//! Measures the readers run together in one process: `readtogether <cache.json> <paths-file> <history-dir> <list-file>
//! <days>` reads the cache head and the wanted verdicts, then lists the session store under `<history-dir>` (the list
//! of folders kept in `<list-file>`) twice, and asks the transcripts changed in the last `<days>` days whether they
//! name a path. Prints the CPU time and the peak footprint after each reader. Trial program: it is not the engine.

use std::collections::HashSet;
use std::path::Path;
use swarmjanitor::cachefile::{read_cache_for, read_head};
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, file, list, history, store, days] = &args[..] else {
        eprintln!("usage: readtogether <cache.json> <paths-file> <history-dir> <list-file> <days>");
        std::process::exit(2);
    };
    let days: f64 = days.parse().unwrap_or(1.0);
    let Ok(text) = std::fs::read_to_string(list) else {
        eprintln!("readtogether: cannot read {list}");
        std::process::exit(1);
    };
    let wanted: HashSet<String> = text
        .lines()
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    let step = |name: &str, extra: String| {
        println!(
            "{name} cpu_ms {:.1} peak_rss_bytes {} {extra}",
            cpu_ms(),
            peak_rss_bytes()
        );
    };
    step("start", String::new());
    let head = read_head(Path::new(file)).map_or(0, |h| h.len());
    let cache = read_cache_for(Path::new(file), &wanted);
    step(
        "cache",
        format!(
            "head_fields {head} verdicts {}",
            cache.map_or(0, |c| c.verdicts.len())
        ),
    );
    let mut t = Transcripts::new(history, Some(store));
    let since = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64))
        - days * 86_400_000.0;
    let roots = vec![(history.clone(), 1usize)];
    let path = format!("{}/zz-not-there/x", history.trim_end_matches('/'));
    for pass in ["first", "second"] {
        let hit = t.mentioned(&roots, &|_| false, &path, since);
        t.end_look();
        step(
            pass,
            format!("mentioned {hit} folders_read {}", t.folders_read),
        );
    }
}
