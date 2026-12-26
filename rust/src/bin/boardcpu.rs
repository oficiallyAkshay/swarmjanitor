//! Measures the board reader on a real records file: `boardcpu <records file> [passes] [rows]` reads the file the way the
//! engine does (`BoardOwner::from_files`; with a third argument `rows`, the old `Board::from_file` that keeps every row) and prints the size of the file, the rows of `runs` and `tickets`, and the CPU time
//! of each pass. Read the peak footprint from outside with `/usr/bin/time -l`. Trial program: it reads only.

use swarmjanitor::cpu_ms;
use swarmjanitor::owners::board::{Board, BoardOwner, BoardSpec};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(db) = args.get(1) else {
        eprintln!("usage: boardcpu <records file> [passes] [rows]");
        std::process::exit(2);
    };
    let passes: usize = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(3);
    let rows_mode = args.get(3).is_some_and(|m| m == "rows");
    let bytes = std::fs::metadata(db).map(|m| m.len()).unwrap_or(0);
    println!("file bytes {bytes}");
    for pass in 1..=passes {
        let start = cpu_ms();
        if !rows_mode {
            let spec = BoardSpec {
                db,
                worktrees: "/nonexistent",
                work: Some("/nonexistent-work"),
            };
            match BoardOwner::from_files(&[spec]) {
                Ok(_) => println!("pass {pass}: streamed cpu_ms {:.1}", cpu_ms() - start),
                Err(e) => {
                    println!("pass {pass}: error {e:?}");
                    std::process::exit(1);
                }
            }
            continue;
        }
        match Board::from_file(db, "/nonexistent", None) {
            Ok(b) => println!(
                "pass {pass}: runs {} tickets {} cpu_ms {:.1}",
                b.runs.len(),
                b.tickets.len(),
                cpu_ms() - start
            ),
            Err(e) => {
                println!("pass {pass}: error {e:?}");
                std::process::exit(1);
            }
        }
    }
    // Linux only: the peak resident size of this process, a Linux figure and no Mac number.
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines().filter(|l| l.starts_with("VmHWM")) {
            println!("{line}");
        }
    }
}
