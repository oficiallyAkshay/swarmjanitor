//! Measures the repeat look of the transcript reader: `transcpu <history> [events] [repeats]` runs a first look and the
//! repeat looks (three unless told) and prints the CPU time, the chunks trusted and the folders opened of each. With `events` a file event stream
//! runs over the history and feeds each look, so a chunk no event named costs no stat (macOS only). Trial program: it
//! reads only (it is not the engine).

use std::time::Instant;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next() else {
        eprintln!("usage: transcpu <history> [events] [repeats]");
        std::process::exit(2);
    };
    let root = std::fs::canonicalize(&root).map_or(root, |p| p.to_string_lossy().into_owned());
    let events = args.next().as_deref() == Some("events");
    let repeats: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(3);
    let mut t = Transcripts::new(&root, None);
    if events {
        if !swarmjanitor::sys::start_events(std::slice::from_ref(&root)) {
            eprintln!("the file event stream could not start");
            std::process::exit(1);
        }
        t.attach_events();
    }
    for name in std::iter::once("first").chain(std::iter::repeat_n("repeat", repeats)) {
        let (c0, t0) = (cpu_ms(), Instant::now());
        if events {
            let d = swarmjanitor::sys::take_dirty();
            if d.rescan {
                t.events_lost();
            } else {
                t.note_dirty(&d.folders);
            }
        }
        let _ = t.short_scratches_of("none", &[]);
        t.end_look();
        println!(
            "{name}: folders_trusted {} folders_read {} cpu_ms {:.1} wall_ms {:.1}",
            t.folders_trusted,
            t.folders_read,
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0
        );
    }
}
