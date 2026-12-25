//! Measures the transcripts reader's repeat look: `transcpu <history> plain|fed` runs a first look and three repeat
//! looks and prints the CPU time of each (`fed`: the look is fed by file events and none is named). Trial program: it
//! reads only (it is not the engine). Read the peak memory from outside with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(root), Some(mode)) = (args.next(), args.next()) else {
        eprintln!("usage: transcpu <history> plain|fed");
        std::process::exit(2);
    };
    let mut t = Transcripts::new(&root, None);
    if mode == "fed" {
        t.follow_events();
    }
    for name in ["first", "repeat", "repeat", "repeat"] {
        let (c0, r0) = (cpu_ms(), t.folders_read);
        let found = t.short_scratches_of("no-such-session", &[]).1.len();
        t.end_look();
        println!(
            "{name}: found {found} folders_read {} cpu_ms {:.2}",
            t.folders_read - r0,
            cpu_ms() - c0
        );
    }
}
