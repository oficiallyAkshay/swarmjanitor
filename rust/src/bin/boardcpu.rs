//! Measures the board reader on a real records file: `boardcpu <records file> [passes]` reads the file the way the
//! engine does (`Board::from_file`) and prints the size of the file, the rows of `runs` and `tickets`, and the CPU time
//! of each pass. Read the peak footprint from outside with `/usr/bin/time -l`. Trial program: it reads only.

use swarmjanitor::cpu_ms;
use swarmjanitor::owners::board::Board;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(db) = args.get(1) else {
        eprintln!("usage: boardcpu <records file> [passes]");
        std::process::exit(2);
    };
    let passes: usize = args.get(2).and_then(|p| p.parse().ok()).unwrap_or(3);
    let bytes = std::fs::metadata(db).map(|m| m.len()).unwrap_or(0);
    println!("file bytes {bytes}");
    for pass in 1..=passes {
        let start = cpu_ms();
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
}
