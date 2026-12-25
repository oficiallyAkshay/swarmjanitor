//! `swarmjanitor-rs`: the Rust engine, in preview. Options: `--dir <settings folder>`, `--walk-root <folder>` (repeatable; turns the disk walk on) and `--turns <n>` (stop after
//! n turns; for tests and measuring). Exit 0 on a stop, 0 when another Rust engine holds the lock, 2 on a bad option
//! or an unreadable settings folder.

use std::io::stdout;
use std::time::Duration;
use swarmjanitor::consts::{
    PROCESS_LIST_EVERY_S, REPORT_FILE, TRANSCRIPT_EVERY_S, WALK_EVERY_S, WALK_REST_MS, WATCH_MS,
};
use swarmjanitor::events::Split;
use swarmjanitor::lock::{Lock, LockError};
use swarmjanitor::log::{Log, Value};
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::{readings, run, settings};

fn main() {
    let mut log = Log::new(stdout());
    let (mut dir, mut turns, mut roots, mut history) = (None, None, Vec::new(), None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--dir", Some(v)) => dir = Some(v),
            ("--turns", Some(v)) => match v.parse::<u64>() {
                Ok(n) => turns = Some(n),
                Err(_) => return usage(&mut log, "--turns is not a number"),
            },
            ("--walk-root", Some(v)) => roots.push(v),
            ("--history", Some(v)) => history = Some(v),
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
    let history = history.map(|h| swarmjanitor::events::real_roots(vec![h]).remove(0));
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
    // The one file event stream feeds both readers: the walk and the transcript reader each take their share.
    let mut stream_roots = roots.clone();
    stream_roots.extend(history.clone());
    let streaming = !stream_roots.is_empty() && swarmjanitor::start_events(&stream_roots);
    let split = std::cell::RefCell::new(Split::new(history.as_deref().unwrap_or("")));
    let pull = || {
        if streaming {
            split.borrow_mut().add(swarmjanitor::take_dirty());
        }
    };
    let mut walk_events = || {
        pull();
        split.borrow_mut().take_walk()
    };
    let mut history_events = || {
        pull();
        split.borrow_mut().take_history()
    };
    // The preview's question to the transcript reader: how many transcripts name a probe session.
    let mut ask = |t: &mut Transcripts| t.short_scratches_of("probe", &[]).1.len();
    let mut reader = history.as_deref().map(|h| Transcripts::new(h, None));
    let transcripts = reader.as_mut().map(|t| run::TranscriptJob {
        every_turns: TRANSCRIPT_EVERY_S,
        history: t,
        events: &mut history_events,
        ask: &mut ask,
    });
    if roots.is_empty() {
        run::run_jobs(
            &mut log,
            turns,
            wait,
            None,
            Some(procs),
            Some(spell),
            transcripts,
            Some(&report),
        );
        return;
    }
    // Memory is hot at warn or critical (2 or 4), as the Node engine reads it; unreadable counts as cool.
    let mut hot = || swarmjanitor::pressure_level().is_some_and(|l| l >= 2);
    let mut level = swarmjanitor::pressure_level;
    let mut rest = || std::thread::sleep(Duration::from_millis(WALK_REST_MS));
    let job = run::WalkJob {
        roots,
        every_turns: WALK_EVERY_S,
        cache_file: Some(dir.join("cache.json")),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: if streaming {
            Some(&mut walk_events)
        } else {
            None
        },
    };
    run::run_jobs(
        &mut log,
        turns,
        wait,
        Some(job),
        Some(procs),
        Some(spell),
        transcripts,
        Some(&report),
    );
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}
