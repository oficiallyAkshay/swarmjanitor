//! Measures the rule registry read on a Mac: `registry_pass <manifest.json> [<rules.json>] [<reads>]` reads the
//! manifest (a JSON list of rules) and the user's file `<reads>` times (default 1) and prints the CPU time of the
//! reads and the footprint of this process. Trial program: it reads only the files it was given. Read the peak from
//! outside as well, with `/usr/bin/time -l`.

use swarmjanitor::registry::Registry;
use swarmjanitor::{cpu_ms, footprint_bytes};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let manifest =
        std::fs::read_to_string(a.get(1).map(String::as_str).unwrap_or("")).unwrap_or_default();
    let user = a
        .get(2)
        .filter(|p| !p.is_empty())
        .and_then(|p| std::fs::read_to_string(p).ok());
    let reads: usize = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(1);
    let c0 = cpu_ms();
    let mut print = 0;
    let mut rules = 0;
    for _ in 0..reads {
        let reg = Registry::read(&manifest, user.as_deref());
        rules = reg.rules.len();
        print = reg.rules_print().len();
    }
    let used = cpu_ms() - c0;
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!("rules {rules} print_bytes {print} reads {reads} cpu_ms_total {used:.3} cpu_ms_each {:.4} footprint_bytes {now} peak_footprint_bytes {peak}", used / reads as f64);
}
