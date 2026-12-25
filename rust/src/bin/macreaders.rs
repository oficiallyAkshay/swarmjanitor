//! Measures the two Mac reads of the judge's look: `macreaders <passes>` reads the boot time (`kern.boottime`) and the
//! working folder of every process of the list (`proc_pidinfo`), and prints the CPU of each read for each pass and the
//! counts read and refused. Trial program: it reads only. Read the peak from outside with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;
use swarmjanitor::sys::{boot_ms, kern_proc_all, procfiles};

/// Bytes of one `kinfo_proc` on macOS and the offset of its pid.
const KINFO_SIZE: usize = 648;
const OFF_PID: usize = 40;

fn main() {
    let passes: u32 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1);
    for pass in 1..=passes {
        let t0 = cpu_ms();
        let boot = boot_ms();
        let t1 = cpu_ms();
        let table = kern_proc_all().unwrap_or_default();
        let pids: Vec<i32> = table
            .as_chunks::<KINFO_SIZE>()
            .0
            .iter()
            .map(|e| {
                u32::from_ne_bytes([e[OFF_PID], e[OFF_PID + 1], e[OFF_PID + 2], e[OFF_PID + 3]])
                    as i32
            })
            .collect();
        let t2 = cpu_ms();
        let read = pids
            .iter()
            .filter(|p| procfiles::cwd(**p).is_some())
            .count();
        let t3 = cpu_ms();
        println!(
            "pass {pass}: boot {} in {:.3} ms; list {} processes in {:.3} ms; cwd read {} refused {} in {:.3} ms",
            boot.map_or("none".into(), |b| b.to_string()),
            t1 - t0,
            pids.len(),
            t2 - t1,
            read,
            pids.len() - read,
            t3 - t2
        );
    }
}
