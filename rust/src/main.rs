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
            None,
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
        let mut t = Transcripts::new(h, list.to_str());
        t.attach_events();
        std::rc::Rc::new(std::cell::RefCell::new(t))
    });
    // One look for each walk, read from the machine: working folders, open files, processes, the protected list and the
    // session folders. The folder turn judges each folder the walk asked about with its real owner and git answer.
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
    let judging = std::cell::RefCell::new(judging);
    let mut look = || {
        use swarmjanitor::run::Judge;
        judging.borrow_mut().begin();
        judging.borrow().look().unwrap_or_default()
    };
    let mut owner = |f: &swarmjanitor::types::Folder| judging.borrow_mut().owner_of(&f.path);
    let mut git = |f: &swarmjanitor::types::Folder| swarmjanitor::lookread::git_of_folder(&f.path);
    let folders = run::FolderJob {
        look: &mut look,
        owner: &mut owner,
        git: &mut git,
    };
    let mut shared = Shared(&judging);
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
        judge: Some(&mut shared),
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
        Some(folders),
    );
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}

/// The one `Judging` of the loop, shared by the walk's judge and the folder turn's look and owner answers.
struct Shared<'a>(&'a std::cell::RefCell<swarmjanitor::lookread::Judging>);

impl swarmjanitor::run::Judge for Shared<'_> {
    fn begin(&mut self) {
        self.0.borrow_mut().begin();
    }
    fn ask(&mut self, path: &str) -> swarmjanitor::types::Verdict {
        self.0.borrow_mut().ask(path)
    }
    fn look_print(&mut self) -> Option<String> {
        self.0.borrow_mut().look_print()
    }
    fn print(&mut self, path: &str) -> Option<String> {
        self.0.borrow_mut().print(path)
    }
}
