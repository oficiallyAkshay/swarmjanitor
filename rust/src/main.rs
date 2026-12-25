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
use swarmjanitor::owners::transcripts::Transcripts;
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
    // The loop's own look, read once for each walk: the rule registry (shipped facts with the user's `rules.json`), the
    // process list, the owner list (the desktop app's records and the headless session files; a board or an owner
    // command named in `settings.json` has no reader here, so the list is then unread and every item that asks its
    // session is kept), the boot time and whether space is low.
    let owner_paths = swarmjanitor::ownlookread::OwnerPaths::under(
        home.as_deref().unwrap_or(""),
        &dir.to_string_lossy(),
    );
    let rules_file = dir.join("rules.json");
    let mut own_look = || {
        let (procs, boot_ms) = swarmjanitor::ownlook::read_processes(|| {
            swarmjanitor::sys::kern_proc_all()
                .map(|t| swarmjanitor::readings::parse_where(&t, &|_| true))
        });
        let user = std::fs::read_to_string(&rules_file).ok();
        swarmjanitor::ownlook::OwnLook {
            registry: swarmjanitor::ownlookread::registry(user.as_deref()),
            owners: home.as_deref().and_then(|_| {
                swarmjanitor::ownlookread::read_owners(&owner_paths, procs.as_deref())
            }),
            procs,
            boot_ms,
            low_space: swarmjanitor::ownlookread::is_low(swarmjanitor::free_pct()),
        }
    };
    // The transcript reader is fed by the same stream: its history folder is watched too and the reader trusts every
    // folder the stream did not name. No history folder (no Claude here) means no reader.
    let claude = std::env::var("CLAUDE_CONFIG_DIR").ok();
    let history = settings::history_dir(claude.as_deref(), home.as_deref())
        .and_then(|h| std::fs::canonicalize(h).ok())
        .and_then(|h| h.to_str().map(str::to_string));
    let mut watched = roots.clone();
    watched.extend(history.iter().cloned());
    let streaming = swarmjanitor::start_events(&watched);
    let transcripts = history.as_deref().filter(|_| streaming).map(|h| {
        let list = dir.join("transcripts.list");
        let mut t = Transcripts::new(h, list.to_str());
        t.attach_events();
        std::rc::Rc::new(std::cell::RefCell::new(t))
    });
    // The judge asks the session folders for the owner of each folder the cache did not answer, one look a walk.
    let mut judging = swarmjanitor::lookread::Judging::new(
        swarmjanitor::lookread::SessionPaths::under(home.as_deref().unwrap_or_default()),
        std::env::var("CLAUDE_CONFIG_DIR").ok(),
        uid,
        Some(dir.clone()),
    );
    // The registered rules are not ported, so the rules print is the empty list and a boot minute of 0 (the judge's
    // boot time is left at 0 too). It differs from Node's print, so Node's keeps are asked again, never trusted.
    let mut look_rules = || "[[],0]".to_string();
    if let Some(t) = &transcripts {
        judging = judging.with_transcripts(t.clone());
    }
    let job = run::WalkJob {
        roots,
        every_turns: WALK_EVERY_S,
        cache_file: Some(dir.join("cache.json")),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: if streaming { Some(&mut events) } else { None },
        look: None,
        owns_cache: false,
        own_look: Some(&mut own_look),
        judge: Some(&mut judging),
        transcripts,
        look_rules: Some(&mut look_rules),
    };
    run::run_jobs(
        &mut log,
        turns,
        wait,
        Some(job),
        Some(procs),
        Some(spell),
        Some(&report),
    );
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}
