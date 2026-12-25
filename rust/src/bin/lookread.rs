//! Measures the re-read of every process on a Mac: `lookread <passes>` reads the process list, then the working folder
//! and the open files of each process of this user, and prints the CPU of each step. Trial program; it only reads.
use swarmjanitor::{cpu_ms, current_uid, proc_cwd, proc_open_paths, readings};

fn main() {
    let passes: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(3);
    let me = current_uid();
    for _ in 0..passes {
        let c0 = cpu_ms();
        let all = readings::processes_where(&|_| true);
        let c1 = cpu_ms();
        let mine: Vec<_> = all.iter().filter(|p| p.uid == me).collect();
        let cwds = mine.iter().filter_map(|p| proc_cwd(p.pid)).count();
        let c2 = cpu_ms();
        let files: usize = mine
            .iter()
            .filter_map(|p| proc_open_paths(p.pid))
            .map(|v| v.len())
            .sum();
        let c3 = cpu_ms();
        println!(
            "processes {} mine {} cwds {} files {} listMs {:.1} cwdMs {:.1} filesMs {:.1}",
            all.len(),
            mine.len(),
            cwds,
            files,
            c1 - c0,
            c2 - c1,
            c3 - c2
        );
    }
}
