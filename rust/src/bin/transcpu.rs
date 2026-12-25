//! Measures the repeat look of the transcript reader: `transcpu <empty folder> [folders]` builds a history of
//! `folders` folders (default 20,000) with one transcript each, then prints the CPU time of a repeat look with no
//! change, once with the reader on its own (one `lstat` for each folder) and once fed by the event stream. Trial
//! program: it is not the engine.

use std::fs;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(root) = args.get(1) else {
        eprintln!("usage: transcpu <empty folder> [folders]");
        std::process::exit(2);
    };
    let n: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20_000);
    let hist = fs::canonicalize(root).unwrap_or_else(|e| {
        eprintln!("transcpu: {root}: {e}");
        std::process::exit(1);
    });
    for i in 0..n {
        let d = hist.join(format!("p{}/s{i}", i % 200));
        fs::create_dir_all(&d).expect("make folder");
        fs::write(d.join(format!("t{i}.jsonl")), "{}\n").expect("write transcript");
    }
    let h = hist.to_str().expect("utf8 path");
    for events in [false, true] {
        let mut t = Transcripts::new(h, None);
        if events {
            t.attach_events();
        }
        let _ = t.short_scratches_of("none", &[]);
        let total_ms = cpu_ms();
        let read = t.folders_read;
        t.end_look();
        let before = cpu_ms();
        let _ = t.short_scratches_of("none", &[]);
        let repeat = cpu_ms() - before;
        println!(
            "events {events} folders {n} total_cpu_ms_after_first_look {total_ms:.1} repeat_look_cpu_ms {repeat:.2} opened_on_repeat {} trusted {}",
            t.folders_read - read,
            t.folders_trusted
        );
    }
}
