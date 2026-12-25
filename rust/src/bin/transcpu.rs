//! Measures the repeat look of the transcript reader: `transcpu <history>` runs a first look and three repeat looks and
//! prints the CPU time, the folders stat and the folders opened of each. Trial program: it reads only (it is not the engine).

use std::time::Instant;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let Some(root) = std::env::args().nth(1) else {
        eprintln!("usage: transcpu <history>");
        std::process::exit(2);
    };
    let mut t = Transcripts::new(&root, None);
    for name in ["first", "repeat", "repeat", "repeat"] {
        let (c0, t0) = (cpu_ms(), Instant::now());
        let _ = t.short_scratches_of("none", &[]);
        t.end_look();
        println!(
            "{name}: folders_stat {} folders_read {} cpu_ms {:.1} wall_ms {:.1}",
            t.folders_stat,
            t.folders_read,
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0
        );
    }
}
