//! Measures the repeat look of the transcript reader: `transcpu <history> [events] [ask]` runs a first look and three repeat
//! looks and prints the CPU time, the chunks trusted and the folders opened of each. With `events` a file event stream
//! runs over the history and feeds each look, so a chunk no event named costs no stat (macOS only). Trial program: it
//! reads only (it is not the engine). With `ask` each look also asks `mentioned` over a path no transcript names, which
//! checks the size of every transcript the stream did not name (`files_stat` counts the checks).

use std::time::Instant;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next() else {
        eprintln!("usage: transcpu <history> [events] [ask]");
        std::process::exit(2);
    };
    let root = std::fs::canonicalize(&root).map_or(root, |p| p.to_string_lossy().into_owned());
    let rest: Vec<String> = args.collect();
    let events = rest.iter().any(|a| a == "events");
    let ask = rest.iter().any(|a| a == "ask");
    let mut t = Transcripts::new(&root, None);
    if events {
        if !swarmjanitor::sys::start_events(std::slice::from_ref(&root)) {
            eprintln!("the file event stream could not start");
            std::process::exit(1);
        }
        t.attach_events();
    }
    for name in ["first", "repeat", "repeat", "repeat"] {
        let (c0, t0) = (cpu_ms(), Instant::now());
        if events {
            let d = swarmjanitor::sys::take_dirty();
            if d.rescan {
                t.events_lost();
            } else {
                t.note_dirty(&d.folders);
                t.note_files(&d.files, d.files_lost);
            }
        }
        if ask {
            let roots = vec![("/work/root".to_string(), 1usize)];
            let _ = t.mentioned(&roots, &|_| false, "/work/root/zeta", 0.0);
        } else {
            let _ = t.short_scratches_of("none", &[]);
        }
        t.end_look();
        println!(
            "{name}: files_stat {} folders_trusted {} folders_read {} cpu_ms {:.1} wall_ms {:.1}",
            t.files_stat,
            t.folders_trusted,
            t.folders_read,
            cpu_ms() - c0,
            t0.elapsed().as_secs_f64() * 1000.0
        );
    }
}
