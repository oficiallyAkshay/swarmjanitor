//! A measurement, not a check: run it on a Mac with
//! `cargo test --release --locked --test owners_measure -- --ignored --nocapture`.
//! It prints the CPU time of the process list and of each environment reader, for every process and for ten chosen.

#![cfg(target_os = "macos")]

use swarmjanitor::owners::{launchd_jobs, session_marks};
use swarmjanitor::readings::{fill_usage, processes};
use swarmjanitor::{cpu_ms, peak_rss_bytes};

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let c0 = cpu_ms();
    let t0 = std::time::Instant::now();
    let out = f();
    println!(
        "{label}: cpu {:.2} ms, wall {:.2} ms",
        cpu_ms() - c0,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    out
}

#[test]
#[ignore]
fn measure_the_readers() {
    let mut list = timed("process list", processes);
    let all: Vec<i32> = list.iter().map(|p| p.pid).filter(|p| *p > 1).collect();
    let ten: Vec<i32> = all.iter().copied().take(10).collect();
    println!(
        "processes {}, chosen all {}, chosen few {}",
        list.len(),
        all.len(),
        ten.len()
    );
    timed("usage, all", || fill_usage(&mut list, &all));
    timed("usage, ten", || fill_usage(&mut list, &ten));
    let m = timed("session marks, all", || session_marks(&list, &all));
    timed("session marks, ten", || session_marks(&list, &ten));
    let j = timed("launchd jobs, all", || launchd_jobs(&list, &all));
    timed("launchd jobs, ten", || launchd_jobs(&list, &ten));
    println!("marks found {}, answers {}", m.len(), j.len());
    println!("peak rss {} KB", peak_rss_bytes() / 1024);
}
