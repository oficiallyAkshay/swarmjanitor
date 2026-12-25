//! Measures the repeat walk: `walkcpu <root>` runs a first pass and a repeat pass of the folder cache and prints the
//! CPU time and the peak memory of each. Trial program: it reads only (it is not the engine).

use std::time::Instant;
use swarmjanitor::walk::{Pacer, Walker};
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn main() {
    let Some(root) = std::env::args().nth(1) else {
        eprintln!("usage: walkcpu <root>");
        std::process::exit(2);
    };
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    for name in ["first", "repeat", "repeat"] {
        let (c0, t0) = (cpu_ms(), Instant::now());
        let p = w.pass_with(&root, &mut pacer, &mut |_| {});
        println!(
            "{name}: folders {} opened {} changed {} cpu_ms {:.1} wall_ms {:.1} cache_bytes {} peak_rss_bytes {}",
            p.folders,
            p.opened,
            p.changed_count,
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0,
            w.bytes(),
            peak_rss_bytes()
        );
    }
    // The event-fed pass: the stream names `n` folders spread over the tree (argument 2, default 100).
    let n: usize = std::env::args()
        .nth(2)
        .and_then(|v| v.parse().ok())
        .unwrap_or(100);
    let dirty = some_folders(&root, n);
    for _ in 0..2 {
        let (c0, t0) = (cpu_ms(), Instant::now());
        let p = w.pass_events(&root, &dirty, &mut pacer);
        println!(
            "events({n}): folders {} opened {} changed {} cpu_ms {:.2} wall_ms {:.2} peak_rss_bytes {}",
            p.folders,
            p.opened,
            p.changed.len(),
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0,
            peak_rss_bytes()
        );
    }
}

/// `n` folders spread over the tree, listed before the timer starts (the stream would have named them).
fn some_folders(root: &str, n: usize) -> Vec<String> {
    let mut all = vec![root.to_string()];
    let mut i = 0;
    while i < all.len() {
        if let Ok(rd) = std::fs::read_dir(&all[i]) {
            let mut names: Vec<String> = rd
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path().to_string_lossy().into_owned())
                .collect();
            names.sort();
            all.extend(names);
        }
        i += 1;
    }
    let step = (all.len() / n.max(1)).max(1);
    all.into_iter().step_by(step).take(n).collect()
}
