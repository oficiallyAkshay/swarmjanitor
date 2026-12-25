//! `swarmjanitor-rs`: the Rust engine, in preview. Options: `--dir <settings folder>`, `--walk-root <folder>` (repeatable; turns the disk walk on) and `--turns <n>` (stop after
//! n turns; for tests and measuring). Exit 0 on a stop, 0 when another Rust engine holds the lock, 2 on a bad option
//! or an unreadable settings folder.

use std::io::stdout;
use std::time::Duration;
use swarmjanitor::consts::{
    PROCESS_LIST_EVERY_S, REPORT_FILE, WALK_EVERY_S, WALK_REST_MS, WATCH_MS,
};
use swarmjanitor::lock::{Lock, LockError};
use swarmjanitor::log::{Log, Value};
use swarmjanitor::{readings, run, settings};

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
    let roots = swarmjanitor::events::real_roots(roots);
    let wait = Duration::from_millis(WATCH_MS);
    let uid = swarmjanitor::current_uid();
    let rule = readings::orphan_of(uid);
    let mut read = || readings::processes_where(&rule);
    let procs = run::ProcessJob {
        every_turns: PROCESS_LIST_EVERY_S,
        read: &mut read,
    };
    let report = dir.join(REPORT_FILE);
    let mut level = swarmjanitor::pressure_level;
    let spell = run::SpellJob {
        dir: dir.clone(),
        level: &mut level,
    };
    if roots.is_empty() {
        run::run_jobs(
            &mut log,
            turns,
            wait,
            None,
            Some(procs),
            Some(spell),
            Some(&report),
        );
        return;
    }
    // Memory is hot at warn or critical (2 or 4), as the Node engine reads it; unreadable counts as cool.
    let mut hot = || swarmjanitor::pressure_level().is_some_and(|l| l >= 2);
    let mut level = swarmjanitor::pressure_level;
    let mut rest = || std::thread::sleep(Duration::from_millis(WALK_REST_MS));
    // The file event stream feeds the turns between two walks; with no stream (another system) the timed walk stands alone.
    let mut events = || swarmjanitor::take_dirty();
    // The transcript history is on the same stream, so a look lists it again only when the stream names it.
    let history = home
        .as_deref()
        .map(|h| format!("{}/.claude/projects", h.trim_end_matches('/')))
        .filter(|h| std::path::Path::new(h).is_dir())
        .map(|h| swarmjanitor::events::real_roots(vec![h]).remove(0));
    let mut stream_roots = roots.clone();
    stream_roots.extend(history.clone());
    let streaming = swarmjanitor::start_events(&stream_roots);
    let list_file = dir.join("transcripts.list");
    let mut transcripts = history
        .as_deref()
        .map(|h| swarmjanitor::owners::transcripts::Transcripts::new(h, list_file.to_str()));
    let job = run::WalkJob {
        roots,
        every_turns: WALK_EVERY_S,
        cache_file: Some(dir.join("cache.json")),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: if streaming { Some(&mut events) } else { None },
    };
    let tjob = match (history, transcripts.as_mut(), streaming) {
        (Some(history_dir), Some(transcripts), true) => Some(run::TranscriptJob {
            history_dir,
            transcripts,
        }),
        _ => None,
    };
    run::run_all(
        &mut log,
        turns,
        wait,
        Some(job),
        Some(procs),
        Some(spell),
        Some(&report),
        tjob,
    );
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}
