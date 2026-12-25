//! Measures the event-fed pass on any system: `batchcpu <root> <count> [rounds]` fills the folder cache with a first
//! pass, then runs `pass_events` on `count` folders of the tree and prints the CPU time of each round.
//! Trial program: it reads only (it is not the engine).

use swarmjanitor::cpu_ms;
use swarmjanitor::walk::{Pacer, Walker};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (Some(root), Some(count)) = (a.get(1), a.get(2).and_then(|c| c.parse::<usize>().ok())) else {
        eprintln!("usage: batchcpu <root> <count> [rounds]");
        std::process::exit(2);
    };
    let rounds: usize = a.get(3).and_then(|r| r.parse().ok()).unwrap_or(5);
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    let mut all: Vec<String> = Vec::new();
    w.pass_with(root, &mut pacer, &mut |p| all.push(p.to_string_lossy().into_owned()));
    let step = (all.len() / count.max(1)).max(1);
    let batch: Vec<&str> = all.iter().step_by(step).take(count).map(String::as_str).collect();
    for round in 0..rounds {
        let c0 = cpu_ms();
        let p = w.pass_events(&batch);
        println!(
            "round {round}: batch {} opened {} cpu_ms {:.3}",
            batch.len(),
            p.opened,
            cpu_ms() - c0
        );
    }
}
