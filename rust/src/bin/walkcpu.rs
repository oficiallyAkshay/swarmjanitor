//! Measures the repeat walk: `walkcpu <root>` runs a first pass and a repeat pass of the folder cache and prints the
//! CPU time and the peak memory of each. Trial program: it reads only (it is not the engine).

use std::time::Instant;
use swarmjanitor::walk::{Pacer, Walker};
use swarmjanitor::{cpu_ms, footprint_bytes, peak_rss_bytes};

fn main() {
    let Some(root) = std::env::args().nth(1) else {
        eprintln!("usage: walkcpu <root>");
        std::process::exit(2);
    };
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    let fp = || footprint_bytes().unwrap_or((0, 0));
    println!(
        "start: footprint_bytes {} peak_footprint_bytes {}",
        fp().0,
        fp().1
    );
    for name in ["first", "repeat", "repeat"] {
        let (c0, t0) = (cpu_ms(), Instant::now());
        let p = w.pass_with(&root, &mut pacer, &mut |_| {});
        println!(
            "{name}: folders {} opened {} changed {} cpu_ms {:.1} wall_ms {:.1} cache_bytes {} peak_rss_bytes {} footprint_bytes {} peak_footprint_bytes {}",
            p.folders,
            p.opened,
            p.changed_count,
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0,
            w.bytes(),
            peak_rss_bytes(),
            fp().0,
            fp().1
        );
    }
}
