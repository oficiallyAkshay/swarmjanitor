//! Measures the loop's own look: `lookcost [passes]` takes the look that many times (default 1) and prints the CPU time
//! of each pass and the peak memory. Trial program: it reads only (it is not the engine).

use swarmjanitor::{cpu_ms, loop_look, peak_rss_bytes, readings};

fn main() {
    let passes: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1);
    let list = || readings::processes_where(&|_| true);
    let (cwd, open) = (swarmjanitor::proc_cwd, swarmjanitor::proc_open_paths);
    let boot = swarmjanitor::boot_ms;
    let readers = loop_look::Readers {
        procs: &list,
        cwd: &cwd,
        open_paths: &open,
        boot_ms: &boot,
    };
    let protected = loop_look::protected_list(loop_look::FACTS);
    // SAFETY: getuid has no arguments and cannot fail.
    let uid = unsafe { getuid() };
    for n in 1..=passes {
        let c0 = cpu_ms();
        let look = loop_look::take_look(&readers, 0, uid, protected.clone());
        println!(
            "pass {n}: cpu_ms {:.2} procs {} peak_rss_bytes {}",
            cpu_ms() - c0,
            look.procs.as_ref().map_or(0, |p| p.len()),
            peak_rss_bytes()
        );
    }
}

extern "C" {
    fn getuid() -> u32;
}
