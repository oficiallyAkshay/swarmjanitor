//! `swarmjanitor-rs`: the Rust engine, in preview. Options: `--dir <settings folder>`, `--walk-root <folder>` (repeatable; turns the disk walk on) and `--own-cache yes` (this engine writes `cache.json`; leave it off while the Node engine runs), `--turns <n>` (stop after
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
    let (mut dir, mut turns, mut roots, mut own_cache) = (None, None, Vec::new(), false);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--write-cache" {
            write_cache = true;
            continue;
        }
        match (arg.as_str(), args.next()) {
            ("--dir", Some(v)) => dir = Some(v),
            ("--turns", Some(v)) => match v.parse::<u64>() {
                Ok(n) => turns = Some(n),
                Err(_) => return usage(&mut log, "--turns is not a number"),
            },
            ("--walk-root", Some(v)) => roots.push(v),
            ("--own-cache", Some(v)) if v == "yes" => own_cache = true,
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
        std::rc::Rc::new(std::cell::RefCell::new(Transcripts::for_loop(
            h,
            list.to_str(),
        )))
    });
    // With `--write-cache` the loop takes its own look and writes `cache.json`; without it the Node engine owns the file.
    let uid_now = uid;
    let home_text = home.clone().unwrap_or_default();
    let settings = dir.clone();
    let records = home.as_deref().map(|h| format!("{h}/.claude/projects"));
    let mut take_look = move || {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        swarmjanitor::look::take_look(&swarmjanitor::look::Readings {
            now_ms,
            idle_days: swarmjanitor::judge::DEFAULT_IDLE_DAYS,
            low_space: false,
            uid: uid_now,
            procs: readings::processes_where(&|_| true),
            read_paths: &swarmjanitor::proc_paths,
            protected: swarmjanitor::look::user_protected(&settings),
            home: home_text.clone(),
            owners_readable: records
                .as_deref()
                .is_some_and(|r| std::fs::read_dir(r).is_ok()),
        })
    };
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
        owns_cache: own_cache,
        look: own_cache.then(|| look_spec(&dir)),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: if streaming { Some(&mut events) } else { None },
        look: if write_cache {
            Some(&mut take_look)
        } else {
            None
        },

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

/// The look of the loop's own judge as the cache records it: no owner list (the loop reads none as Node does), a
/// process list, the rules as `rules.json` left them at start, and a boot time of 0 (the loop's look takes none). The
/// print differs from Node's for the same machine, so each engine reuses only the look keeps it wrote itself.
fn look_spec(dir: &std::path::Path) -> run::LookSpec {
    let user = std::fs::read_to_string(dir.join("rules.json"))
        .ok()
        .and_then(|t| swarmjanitor::json::parse(&t));
    let (entries, _) = swarmjanitor::rules::folder_entries(user.as_ref());
    run::LookSpec {
        print: swarmjanitor::lookprint::look_print_rules(false, true, &entries, 0, false),
        rule: None,
        low: false,
    }
}
