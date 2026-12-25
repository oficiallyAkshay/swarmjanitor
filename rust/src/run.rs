//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk rests while memory is hot (the job's `hot`). None of the parts may end a process or
//! remove a folder, and the Node engine's `cache.json` is read, never written.

use crate::cachefile::read_verdicts;
use crate::consts::VERSION;
use crate::events::{write_event_id, EventSink};
use crate::find::find_code_repos;
use crate::log::{Log, Value};
use crate::report::Report;
use crate::slow::{slow_pass, Candidate};
use crate::walk::{Pacer, Walker};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The disk walk as a job of the loop. `hot` says memory is hot and `rest` waits one rest; the caller gives both, so a
/// test runs with no clock and the engine gives the Mac's pressure level.
pub struct WalkJob<'a> {
    pub roots: Vec<String>,
    /// Turns between two walks (`WALK_EVERY_S` of one-second turns).
    pub every_turns: u64,
    /// The Node engine's `cache.json`, read for the verdicts the slow pass may reuse.
    pub cache_file: Option<PathBuf>,
    /// The file event stream: when given, a repeat walk reads only the folders the stream named.
    pub events: Option<Arc<EventSink>>,
    /// Where the last event id is stored, so a restart replays what it missed.
    pub event_id_file: Option<PathBuf>,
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
    let taken = job.events.as_ref().map(|e| e.take());
    let mut fed = false;
    for root in &job.roots {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        // A fed pass needs a cache from an earlier pass and a stream that lost nothing; else the full pass.
        let pass = match &taken {
            Some(t) if !t.rescan && walker.knows(root) => {
                fed = true;
                walker.pass_events(root, &t.dirty, &mut pacer)
            }
            _ => walker.pass_with(root, &mut pacer, &mut |_| {}),
        };
        folders += pass.folders;
        opened += pass.opened;
        changed += pass.changed_count;
    }
    if let (Some(t), Some(f)) = (&taken, &job.event_id_file) {
        if t.last_id > 0 {
            let _ = write_event_id(f, t.last_id);
        }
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
        ("fed", Value::Bool(fed)),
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
pub fn run<W: Write>(log: &mut Log<W>, turns: Option<u64>, wait: Duration) -> u64 {
    run_with(log, turns, wait, None)
}

/// As `run`, with the disk walk when `job` is given.
pub fn run_with<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
) -> u64 {
    run_reported(log, turns, wait, job, None)
}

/// As `run_with`, and rewrites `rust-report.json` at `report_file` after each turn when it is given.
pub fn run_reported<W: Write>(
    log: &mut Log<W>,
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
    let mut done = 0;
    let mut walker = Walker::new();
    let mut report = Report::default();
    while turns.is_none_or(|n| done < n) {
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

    #[test]
    fn the_empty_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(run(&mut log, Some(3), Duration::ZERO), 3);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\"turns\":3"));
    }
}
