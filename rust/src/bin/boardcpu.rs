//! Measures the board reader on a real records file: `boardcpu <records file> [passes]` reads the file the way the
//! engine does (`BoardOwner::from_files`, no row kept) and prints the size of the file, the bytes of hashes kept, and
//! the CPU time of each pass. Read the peak footprint from outside with `/usr/bin/time -l`. Trial program: it reads only.

use swarmjanitor::cpu_ms;
use swarmjanitor::owners::board::BoardOwner;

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
        match BoardOwner::from_files(&[(db.as_str(), "/nonexistent/wt", Some("/nonexistent/work"))])
        {
            Ok(o) => println!(
                "pass {pass}: kept_bytes {} cpu_ms {:.1}",
                o.kept_bytes(),
                cpu_ms() - start
            ),
            Err(e) => {
                println!("pass {pass}: error {e:?}");
                std::process::exit(1);
            }
        }
    }
}
