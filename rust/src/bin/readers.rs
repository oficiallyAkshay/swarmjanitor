//! Trial: cost of the kernel readers (process list, listeners, session marks) on a Mac.
//! `readers [passes]` runs each reader that many times (default 20) and prints counts, time, CPU and footprint.
#[cfg(target_os = "macos")]
fn main() {
    use std::time::Instant;
    use swarmjanitor::{listeners, owners, readings, sys};

    let passes: u32 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(20);
    let me = std::process::id() as i32;
    let footprint = || sys::pid_cpu_footprint(me).map_or(0, |(_, kb)| kb);
    let floor_kb = footprint();
    println!("floor footprint {floor_kb} KB");

    let procs = readings::processes();
    let uid = procs.iter().find(|p| p.pid == me).map_or(0, |p| p.uid);
    let own = procs.iter().filter(|p| p.uid == uid).count();
    println!("processes {} own {own}", procs.len());

    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    for _ in 0..passes {
        let _ = readings::processes();
    }
    report("process list", passes, t, cpu0, footprint(), floor_kb);

    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    for _ in 0..passes {
        let _ = readings::entries();
    }
    report("process table only", passes, t, cpu0, footprint(), floor_kb);

    // Candidates: the caller's own processes that launchd or a dead parent adopted (parent 1).
    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    let mut chosen = 0;
    for _ in 0..passes {
        chosen = readings::processes_where(&readings::orphan_of(uid)).len();
    }
    report(
        "table plus candidates",
        passes,
        t,
        cpu0,
        footprint(),
        floor_kb,
    );
    println!("  candidates {chosen}");

    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    let mut found = 0;
    for _ in 0..passes {
        found = listeners::listener_pids(&procs).len();
    }
    report("listeners", passes, t, cpu0, footprint(), floor_kb);
    println!("  listener pids {found}");

    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    let mut marked = 0;
    for _ in 0..passes {
        marked = owners::session_marks(&procs).len();
    }
    report("session marks", passes, t, cpu0, footprint(), floor_kb);
    println!("  marked pids {marked}");
    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    let mut jobs = 0;
    for _ in 0..passes {
        jobs = owners::launchd_jobs(&procs).len();
    }
    report("launchd jobs", passes, t, cpu0, footprint(), floor_kb);
    println!("  job pids {jobs}");

    // The same two readers over the chosen processes only: the parents and children of this process.
    let picked = owners::chosen_processes(&procs, &[me]);
    let cpu0 = swarmjanitor::cpu_ms();
    let t = Instant::now();
    for _ in 0..passes {
        let _ = owners::session_marks(&picked);
        let _ = owners::launchd_jobs(&picked);
    }
    report(
        "marks and jobs, chosen only",
        passes,
        t,
        cpu0,
        footprint(),
        floor_kb,
    );
    println!("  chosen pids {}", picked.len());
    println!(
        "peak rss {:.2} MB",
        swarmjanitor::peak_rss_bytes() as f64 / 1048576.0
    );
}

#[cfg(target_os = "macos")]
fn report(name: &str, passes: u32, t: std::time::Instant, cpu0: f64, kb: u64, floor_kb: u64) {
    let n = f64::from(passes);
    println!(
        "{name}: {:.2} ms and {:.2} ms CPU for each pass, footprint {kb} KB ({} KB over the floor)",
        t.elapsed().as_secs_f64() * 1000.0 / n,
        (swarmjanitor::cpu_ms() - cpu0) / n,
        kb.saturating_sub(floor_kb)
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("readers: the kernel readers run on a Mac only");
}
