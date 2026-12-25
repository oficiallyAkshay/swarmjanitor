//! The run loop. Each turn reads memory pressure and CPU, asks the watch what to do, logs the verdict changes and the
//! spell lines, and runs a fast pass (reads the process list) when the watch says so. With a `WalkJob` the loop also
//! runs the disk walk at its first turn and then every `every_turns` turns, and the slow pass over the repositories
//! the finder names. The walk rests while memory is hot. None of this may end a process or remove a folder, or write
//! the verdict or status file; the Node engine's `cache.json` is read, never written.

use crate::cachefile::read_verdicts;
use crate::consts::VERSION;
use crate::find::find_code_repos;
use crate::heat::{CpuSpells, Marks, Reading, Watch};
use crate::log::{Log, Obj, Value};
use crate::readings::Source;
use crate::report::Report;
use crate::slow::{slow_pass, Candidate};
use crate::spells::{MemorySpells, Seen};
use crate::walk::{Pacer, Walker};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One fast pass: reads the process list, tells the open memory spell, gives the line for the log. Starts no program.
pub fn fast_pass<S: Source>(source: &mut S, spells: &mut MemorySpells, reason: &str) -> String {
    let t0 = source.now_ms();
    let procs = source.processes();
    let seen: Vec<Seen> = procs.iter().map(Seen::from).collect();
    spells.saw_processes(&seen);
    Obj::new()
        .str("loop", "fast")
        .str("reason", reason)
        .int("processes", procs.len() as i64)
        .int("ms", source.now_ms() - t0)
        .build()
}

/// The disk walk as a job of the loop. `hot` says memory is hot and `rest` waits one rest; the caller gives both, so a
/// test runs with no clock and the engine gives the Mac's pressure level.
pub struct WalkJob<'a> {
    pub roots: Vec<String>,
    /// Turns between two walks (`WALK_EVERY_S` of one-second turns).
    pub every_turns: u64,
    /// The Node engine's `cache.json`, read for the verdicts the slow pass may reuse.
    pub cache_file: Option<PathBuf>,
    pub hot: &'a mut dyn FnMut() -> bool,
    pub rest: &'a mut dyn FnMut(),
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// One walk: the folder-time pass over each root, then the slow pass over the repositories found, against the cached
/// verdicts. Logs one `walk` line.
fn walk_once<W: Write>(
    log: &mut Log<W>,
    walker: &mut Walker,
    job: &mut WalkJob,
    report: &mut Report,
) {
    let cpu0 = crate::cpu_ms();
    let (mut folders, mut opened, mut changed) = (0, 0, 0);
    for root in &job.roots {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        let pass = walker.pass_with(root, &mut pacer, &mut |_| {});
        folders += pass.folders;
        opened += pass.opened;
        changed += pass.changed_count;
    }
    let repos = find_code_repos(&job.roots);
    let mut verdicts = job
        .cache_file
        .as_deref()
        .and_then(read_verdicts)
        .unwrap_or_default();
    let known = verdicts.len();
    let now = now_ms();
    let candidates = repos.found.iter().map(|p| Candidate {
        path: p.clone(),
        print: Box::new(|| None),
    });
    let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
    let slow = slow_pass(candidates, &mut verdicts, now, &mut pacer);
    report.candidates += slow.candidates as u64;
    report.asked += slow.checked as u64;
    report.differs += slow.differs as u64;
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("walk")),
        ("folders", Value::Int(folders as i64)),
        ("opened", Value::Int(opened as i64)),
        ("changed", Value::Int(changed as i64)),
        ("cacheVerdicts", Value::Int(known as i64)),
        ("candidates", Value::Int(slow.candidates as i64)),
        ("cached", Value::Int(slow.cached as i64)),
        ("checked", Value::Int(slow.checked as i64)),
        ("differs", Value::Int(slow.differs as i64)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// Runs `turns` turns (forever when `None`), each `wait` long, and logs one start line and one stop line.
/// Gives the number of turns run.
pub fn run<W: Write, S: Source>(
    log: &mut Log<W>,
    source: &mut S,
    home: &str,
    turns: Option<u64>,
    wait: Duration,
) -> u64 {
    run_with(log, source, home, turns, wait, None)
}

/// As `run`, with the disk walk when `job` is given.
pub fn run_with<W: Write, S: Source>(
    log: &mut Log<W>,
    source: &mut S,
    home: &str,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
) -> u64 {
    run_reported(log, source, home, turns, wait, job, None)
}

/// As `run_with`, and rewrites `rust-report.json` at `report_file` after each turn when it is given.
pub fn run_reported<W: Write, S: Source>(
    log: &mut Log<W>,
    source: &mut S,
    home: &str,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    report_file: Option<&Path>,
) -> u64 {
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("start")),
        ("version", Value::Str(VERSION)),
        ("preview", Value::Bool(true)),
    ]);
    let (mut watch, mut cpu_spells, mut mem_spells) = (
        Watch::new(Marks::default()),
        CpuSpells::default(),
        MemorySpells::new(home),
    );
    let mut done = 0;
    let mut walker = Walker::new();
    let mut report = Report::default();
    while turns.is_none_or(|n| done < n) {
        let t = source.now_ms();
        let reading = Reading {
            pressure: source.pressure(),
            cpu_pct: source.cpu_pct(),
        };
        let tick = watch.tick(t, &reading);
        for line in &tick.lines {
            log.write_object(line);
        }
        if let Some(reason) = tick.fast {
            log.write_object(&fast_pass(source, &mut mem_spells, reason));
        }
        let lines = [
            cpu_spells.tick(t, watch.cpu_hot(), watch.cpu_over_since()),
            mem_spells.update(t, reading.pressure),
        ];
        for line in lines.iter().flatten() {
            log.write_object(line);
        }
        if let Some(j) = job.as_mut() {
            if done % j.every_turns.max(1) == 0 {
                walk_once(log, &mut walker, j, &mut report);
            }
        }
        std::thread::sleep(wait);
        done += 1;
        report.turns = done;
        if let Some(file) = report_file {
            report.write(file, now_ms());
        }
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("stop")),
        ("turns", Value::Int(done as i64)),
    ]);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::Pressure;
    use crate::types::Process;

    /// A source that reads nothing.
    struct Nothing(i64);

    impl Source for Nothing {
        fn now_ms(&mut self) -> i64 {
            self.0 += 1000;
            self.0
        }
        fn pressure(&mut self) -> Option<Pressure> {
            None
        }
        fn cpu_pct(&mut self) -> Option<f64> {
            None
        }
        fn processes(&mut self) -> Vec<Process> {
            Vec::new()
        }
    }

    #[test]
    fn the_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(
            run(&mut log, &mut Nothing(0), "/h", Some(3), Duration::ZERO),
            3
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert!(text.lines().next().unwrap().contains("\"event\":\"start\""));
        assert!(text.lines().last().unwrap().contains("\"turns\":3"));
        // The first turn gives the first verdict and the first fast pass, and nothing else changes.
        assert_eq!(text.lines().count(), 4, "{text}");
    }
}
