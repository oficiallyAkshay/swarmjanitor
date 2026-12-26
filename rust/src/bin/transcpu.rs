//! Measures the repeat look of the transcript reader: `transcpu <history> [events [changed]] [repeats]` runs a first
//! look and the repeat looks (three unless told) and prints the CPU time, the chunks trusted and the folders opened of
//! each. With `events` a file event stream runs over the history and feeds each look, so a chunk no event named costs
//! no stat (macOS only). With `changed` (after `events`) it then adds one new folder with a transcript under the
//! history, waits for the stream and prints a look of a folder that really changed. Trial program: it reads only,
//! except that `changed` adds that one folder.

use std::time::Instant;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(root) = args.next() else {
        eprintln!("usage: transcpu <history> [events [changed]] [repeats]");
        std::process::exit(2);
    };
    let root = std::fs::canonicalize(&root).map_or(root, |p| p.to_string_lossy().into_owned());
    let events = args.next().as_deref() == Some("events");
    let mut changed = false;
    let mut repeats: usize = 3;
    for a in args {
        if events && a == "changed" {
            changed = true;
        } else if let Ok(n) = a.parse() {
            repeats = n;
        }
    }
    let store = std::env::var("TRANSCPU_STORE").ok();
    let mut t = Transcripts::new(&root, store.as_deref());
    if events {
        if !swarmjanitor::sys::start_events(std::slice::from_ref(&root)) {
            eprintln!("the file event stream could not start");
            std::process::exit(1);
        }
        t.attach_events();
    }
    let mut names = vec!["first"];
    names.extend(std::iter::repeat_n("repeat", repeats));
    if changed {
        names.extend(["changed", "after"]);
    }
    let mut made = None;
    for name in names {
        if name == "changed" {
            let dir =
                std::path::Path::new(&root).join(format!("trial-changed-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(
                dir.join("11111111-2222-3333-4444-555555555555.jsonl"),
                "{}\n",
            );
            made = Some(dir);
            std::thread::sleep(std::time::Duration::from_millis(2500));
        }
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
    if let Some(dir) = made {
        let _ = std::fs::remove_dir_all(dir);
    }
}
