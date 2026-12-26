//! A pass over 400 processes starts no program: the pass reads the process list and tells the spell, and no code path
//! in the crate can start one (`no_harm.rs` scans the sources for every way to start a program). On a Mac the test
//! also reads the real process table around a real pass and finds no child of its own.

use std::time::Duration;
use swarmjanitor::heat::{Marks, Reading, Watch};
use swarmjanitor::log::Log;
#[cfg(target_os = "macos")]
use swarmjanitor::readings::Kernel;
use swarmjanitor::readings::{processes, Pressure, Source};
use swarmjanitor::run::{fast_pass, run_jobs, WatchJob};
use swarmjanitor::types::Process;

/// 400 processes, and a count of how many times each part was asked.
struct Four00 {
    t: i64,
    lists: usize,
}

impl Source for Four00 {
    fn now_ms(&mut self) -> i64 {
        self.t += 1000;
        self.t
    }
    fn pressure(&mut self) -> Option<Pressure> {
        Some(Pressure::Warn)
    }
    fn cpu_pct(&mut self) -> Option<f64> {
        Some(12.5)
    }
    fn processes(&mut self) -> Vec<Process> {
        self.lists += 1;
        (1..=400)
            .map(|pid| Process {
                pid,
                ppid: 1,
                started_ms: 7,
                footprint_kb: 2048,
                command: format!("/Applications/Demo {pid}.app/Contents/MacOS/Demo"),
                ..Process::default()
            })
            .collect()
    }
}

fn children_of_this_process() -> Vec<i32> {
    let me = std::process::id() as i32;
    processes()
        .into_iter()
        .filter(|p| p.ppid == me)
        .map(|p| p.pid)
        .collect()
}

#[test]
fn a_pass_over_400_processes_reads_them_once_and_starts_nothing() {
    let mut source = Four00 { t: 0, lists: 0 };
    let line = fast_pass(&mut source, "memory");
    assert!(
        line.contains("\"processes\":400") && line.contains("\"reason\":\"memory\""),
        "{line}"
    );
    assert_eq!(source.lists, 1);
    assert!(children_of_this_process().is_empty());
}

#[test]
fn a_run_of_turns_over_400_processes_starts_no_program_and_reads_a_list_only_when_the_watch_says() {
    let mut source = Four00 { t: 0, lists: 0 };
    let mut log = Log::new(Vec::new());
    assert_eq!(
        run_jobs(
            &mut log,
            Some(40),
            Duration::ZERO,
            None,
            None,
            None,
            None,
            Some(WatchJob {
                source: &mut source,
                guards: None
            })
        ),
        40
    );
    // Memory is at warn all along: a pass at the first turn and then every 5 seconds, not at each turn.
    let text = String::from_utf8(log.into_inner()).unwrap();
    assert_eq!(text.matches("\"loop\":\"fast\"").count(), source.lists);
    assert!((2..40).contains(&source.lists), "{}", source.lists);
    assert!(children_of_this_process().is_empty());
    let mut watch = Watch::new(Marks::default());
    assert!(watch.tick(0, &Reading::default()).fast.is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn a_real_pass_over_the_kernel_table_starts_no_program() {
    assert!(children_of_this_process().is_empty());
    let line = fast_pass(&mut Kernel::default(), "every-30s");
    assert!(!line.contains("\"processes\":0"), "{line}");
    assert!(children_of_this_process().is_empty());
}
