//! `swarmjanitor-rs`: the Rust engine, in preview. Options: `--dir <settings folder>`, `--walk-root <folder>` (repeatable; turns the disk walk on) and `--turns <n>` (stop after
//! n turns; for tests and measuring). Exit 0 on a stop, 0 when another Rust engine holds the lock, 2 on a bad option
//! or an unreadable settings folder.

use std::io::stdout;
use std::time::Duration;
use swarmjanitor::consts::{REPORT_FILE, WALK_EVERY_S, WALK_REST_MS, WATCH_MS};
use swarmjanitor::lock::{Lock, LockError};
use swarmjanitor::log::{Log, Value};
use swarmjanitor::{run, settings};

fn main() {
    let mut log = Log::new(stdout());
    let (mut dir, mut turns, mut roots) = (None, None, Vec::new());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--dir", Some(v)) => dir = Some(v),
            ("--turns", Some(v)) => match v.parse::<u64>() {
                Ok(n) => turns = Some(n),
                Err(_) => return usage(&mut log, "--turns is not a number"),
            },
            ("--walk-root", Some(v)) => roots.push(v),
            _ => return usage(&mut log, "unknown option"),
        }
    }
    let home = std::env::var("HOME").ok();
    let Some(dir) = settings::settings_dir(dir.as_deref(), home.as_deref()) else {
        return usage(&mut log, "no settings folder: set HOME or give --dir");
    };
    if settings::ensure_dir(&dir).is_err() {
        return usage(&mut log, "the settings folder cannot be made");
    }
    let _lock = match Lock::take(&dir) {
        Ok(lock) => lock,
        Err(LockError::Held) => {
            log.write(&[
                ("engine", Value::Str("rust")),
                ("exit", Value::Str("already running")),
            ]);
            return;
        }
        Err(LockError::Io(e)) => return usage(&mut log, &format!("the lock cannot be taken: {e}")),
    };
    let wait = Duration::from_millis(WATCH_MS);
    let report = dir.join(REPORT_FILE);
    if roots.is_empty() {
        run::run_reported(&mut log, turns, wait, None, Some(&report));
        return;
    }
    // Memory is hot at warn or critical (2 or 4), as the Node engine reads it; unreadable counts as cool.
    let mut hot = || swarmjanitor::pressure_level().is_some_and(|l| l >= 2);
    let mut rest = || std::thread::sleep(Duration::from_millis(WALK_REST_MS));
    // The file event stream feeds the walk (macOS only); its last id is kept, so a restart replays what it missed.
    let sink = std::sync::Arc::new(swarmjanitor::events::EventSink::new());
    let id_file = dir.join("rust-event-id");
    let since = swarmjanitor::events::read_event_id(&id_file);
    let streams = roots.len();
    let live = start_streams(&roots, since, &sink);
    let job = run::WalkJob {
        events: (live && streams > 0).then_some(sink),
        event_id_file: Some(id_file),
        roots,
        every_turns: WALK_EVERY_S,
        cache_file: Some(dir.join("cache.json")),
        hot: &mut hot,
        rest: &mut rest,
    };
    run::run_reported(&mut log, turns, wait, Some(job), Some(&report));
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}

/// Starts one stream for each root; true only when every one started (else the walk stays the full pass).
#[cfg(target_os = "macos")]
fn start_streams(
    roots: &[String],
    since: Option<u64>,
    sink: &std::sync::Arc<swarmjanitor::events::EventSink>,
) -> bool {
    roots
        .iter()
        .all(|r| swarmjanitor::sys::fsevents::start(r, since, sink.clone()))
}

#[cfg(not(target_os = "macos"))]
fn start_streams(
    _roots: &[String],
    _since: Option<u64>,
    _sink: &std::sync::Arc<swarmjanitor::events::EventSink>,
) -> bool {
    false
}
