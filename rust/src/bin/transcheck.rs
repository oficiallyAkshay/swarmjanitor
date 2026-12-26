//! Measures the transcript reader on a Mac. `transcheck make <history> <folders>` plants a history of that many
//! folders (three transcripts each, one with a subagent folder below it); `transcheck look <history> <list file>
//! <id>` asks one look for the short scratch numbers of session `id` and prints the folders it opened, its CPU and its
//! footprint. Run `look` twice: the first writes the list, the second reads it. Trial program: read the peak from
//! outside as well, with `/usr/bin/time -l`. `makementions` plants transcripts that name many folders and `mention`
//! asks whether a folder is named (the whole scan when it is not).

use std::fs;
use swarmjanitor::footprint_bytes;
use swarmjanitor::owners::transcripts::Transcripts;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("make") if a.len() == 4 => {
            let n: usize = a[3].parse().unwrap_or(0);
            for i in 0..n {
                let d = format!("{}/-work-project-number-{i:06}", a[2]);
                let sub = format!("{d}/sess{i:06}/subagents");
                if fs::create_dir_all(&sub).is_err() {
                    return;
                }
                for k in 0..3 {
                    let line = format!("{{\"sessionId\":\"id{i:06}x{k}\",\"scratchpadDirectory\":\"/tmp/s/{i}/scratchpad\"}}\n");
                    let _ = fs::write(format!("{d}/id{i:06}x{k}.jsonl"), line);
                }
                let _ = fs::write(format!("{sub}/agent{i:06}.jsonl"), "{}\n");
            }
        }
        Some("look") if a.len() == 5 => {
            let mut t = Transcripts::new(&a[2], Some(&a[3]));
            let (own, all) = t.short_scratches_of(&a[4], &[]);
            println!(
                "own {own:?} all {} folders_read {} footprint {:?}",
                all.len(),
                t.folders_read,
                footprint_bytes()
            );
        }
        Some("makementions") if a.len() == 5 => {
            // <history> <transcripts> <names each>: one folder holds the transcripts, each names that many folders
            // under /tmp/mroot, a fifth of them shared with the next transcript.
            let n: usize = a[3].parse().unwrap_or(0);
            let m: usize = a[4].parse().unwrap_or(0);
            let d = format!("{}/-work-project-mentions", a[2]);
            if fs::create_dir_all(&d).is_err() {
                return;
            }
            for i in 0..n {
                let mut text = String::new();
                for k in 0..m {
                    let name = format!("dir{:07}", i * m * 4 / 5 + k);
                    text.push_str(&format!(
                        "{{\"cmd\":\"ls /tmp/mroot/{name}/sub and more words in the line\"}}\n"
                    ));
                }
                let _ = fs::write(format!("{d}/t{i:06}.jsonl"), text);
            }
        }
        Some("mention") if a.len() == 5 => {
            let mut t = Transcripts::new(&a[2], Some(&a[3]));
            let roots = vec![("/tmp/mroot".to_string(), 1usize)];
            let t0 = std::time::Instant::now();
            let found = t.mentioned(&roots, &|_| false, &format!("/tmp/mroot/{}", a[4]), 0.0);
            println!(
                "found {found} ms {} folders_read {} footprint {:?}",
                t0.elapsed().as_millis(),
                t.folders_read,
                footprint_bytes()
            );
        }
        _ => eprintln!(
            "usage: transcheck make <history> <folders> | makementions <history> <transcripts> <names> | look <history> <list> <id> | mention <history> <list> <name>"
        ),
    }
}
