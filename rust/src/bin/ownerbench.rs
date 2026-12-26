//! Measures the board reader on a Mac: `ownerbench <records file copy> <passes> <items>` reads the file through
//! `Board::from_file`, builds the owner and asks it about `items` folders each pass. Trial program: it reads only,
//! and only a copy of a board file. Read the peak from outside with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::Item;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let db = args.get(1).cloned().unwrap_or_default();
    let passes: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let items: usize = args.get(3).and_then(|a| a.parse().ok()).unwrap_or(400);
    let (mut read_ms, mut ask_ms, mut mine) = (0.0, 0.0, 0usize);
    for _ in 0..passes {
        let c0 = cpu_ms();
        let Ok(board) = Board::from_file(&db, "/wt", Some("/work")) else {
            eprintln!("board file not read");
            std::process::exit(1);
        };
        let c1 = cpu_ms();
        let owner = BoardOwner::new(&[board]);
        for i in 0..items {
            let item = Item {
                path: format!("/wt/OSS-{i}-{}-{}", 1700000000000u64 + i as u64, i % 90),
                ..Item::default()
            };
            if owner.ask(&item).word() != "not mine" {
                mine += 1;
            }
        }
        read_ms += c1 - c0;
        ask_ms += cpu_ms() - c1;
    }
    println!(
        "passes {passes} items {items} answered {mine} read_cpu_ms {read_ms:.1} ask_cpu_ms {ask_ms:.1} cpu_ms_total {:.1}",
        cpu_ms()
    );
}
