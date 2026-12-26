//! Measures the two Mac reads of the judge's look: `macreaders <passes>` reads the boot time (`kern.boottime`) and the
//! working folder of every process of the list (`proc_pidinfo`), and prints the CPU of each read for each pass and the
//! counts read and refused. Trial program: it reads only. Read the peak from outside with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;
use swarmjanitor::readings::processes_where;
use swarmjanitor::sys::{boot_ms, procfiles};

fn main() {
    let mut args = std::env::args().skip(1);
    let passes: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1);
    for pass in 1..=passes {
        let t0 = cpu_ms();
        let boot = boot_ms();
        let t1 = cpu_ms();
        let table = processes_where(&|_| true);
        let t2 = cpu_ms();
        let read = table
            .iter()
            .filter(|p| procfiles::cwd(p.pid).is_some())
            .count();
        let t3 = cpu_ms();
        println!(
            "pass {pass}: boot {} in {:.3} ms; list {} processes in {:.3} ms; cwd read {} refused {} in {:.3} ms",
            boot.map_or("none".into(), |b| b.to_string()),
            t1 - t0,
            table.len(),
            t2 - t1,
            read,
            table.len() - read,
            t3 - t2
        );
    }
}
