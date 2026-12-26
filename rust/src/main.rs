//! `swarmjanitor-rs`: the Rust engine, in preview. Options: `--dir <settings folder>`, `--walk-root <folder>` (repeatable; turns the disk walk on), `--facts <facts.json>` (the protected list the judge reads; with none it keeps every process), `--roots-from-cache yes` (with no `--walk-root`, walk the roots Node keeps in `cache.json`), `--own-cache yes` (this engine writes `cache.json`; leave it off while the Node engine runs) and `--turns <n>` (stop after
//! n turns; for tests and measuring). Exit 0 on a stop, 0 when another Rust engine holds the lock, 2 on a bad option
//! or an unreadable settings folder.

use std::io::stdout;
use std::time::Duration;
use swarmjanitor::consts::{
    PROCESS_LIST_EVERY_S, REPORT_FILE, TRANSCRIPT_EVERY_S, WALK_EVERY_S, WALK_REST_MS, WATCH_MS,
};
use swarmjanitor::lock::{Lock, LockError};
use swarmjanitor::log::{Log, Value};
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::readings::Kernel;
use swarmjanitor::{readings, run, settings};

fn main() {
    let mut log = Log::new(stdout());
    let (mut dir, mut turns, mut roots, mut facts, mut own_cache) =
        (None, None, Vec::new(), None, false);
    let mut roots_from_cache = false;
    let mut args = std::env::args().skip(1).peekable();
    // A first word that is no option is a command of `bin/swarmjanitor.mjs`; `run` goes on to the engine below.
    if args
        .peek()
        .is_some_and(|a| !a.starts_with("--") || a == "--version" || a == "--help")
    {
        if args.peek().map(String::as_str) == Some("run") {
            args.next();
        } else {
            std::process::exit(command(&args.collect::<Vec<_>>()));
        }
    }
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--dir", Some(v)) => dir = Some(v),
            ("--turns", Some(v)) => match v.parse::<u64>() {
                Ok(n) => turns = Some(n),
                Err(_) => return usage(&mut log, "--turns is not a number"),
            },
            ("--walk-root", Some(v)) => roots.push(v),
            ("--facts", Some(v)) => facts = Some(std::path::PathBuf::from(v)),
            ("--own-cache", Some(v)) if v == "yes" => own_cache = true,
            ("--roots-from-cache", Some(v)) if v == "yes" => roots_from_cache = true,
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
    let mut owners = settings::OwnerSettingsReader::default();
    let named_settings = owners.current(&dir).clone();
    let named = &named_settings;
    for why in &named.refused {
        log.write(&[
            ("engine", Value::Str("rust")),
            ("settings", Value::Str("settings.json")),
            ("refused", Value::Str(why)),
        ]);
    }
    let named_owners = swarmjanitor::owners::NamedOwners::new(named);
    if let Some(why) = named_owners.unreadable() {
        log.write(&[
            ("engine", Value::Str("rust")),
            ("owners", Value::Str("board")),
            ("unreadable", Value::Str(why)),
        ]);
    }
    // The preview walks the folders the Node engine last found (`roots` of its `cache.json`), so its verdicts meet Node's.
    if roots_from_cache && roots.is_empty() {
        roots = cached_roots(&dir.join("cache.json"));
    }
    let roots = swarmjanitor::events::real_roots(roots);
    let wait = Duration::from_millis(WATCH_MS);
    let uid = swarmjanitor::current_uid();
    let rule = readings::orphan_of(uid);
    let mut read = || readings::processes_where(&rule);
    // Every process of the user with its full command line, which the protected entries read; another user's keep the short name.
    let mut all = || {
        let mut list = readings::processes_where(&|_| true);
        readings::command_lines_where(&mut list, &|p| p.uid == uid);
        list
    };
    let procs = run::ProcessJob {
        every_turns: PROCESS_LIST_EVERY_S,
        read: &mut read,
        look: Some(run::LookJob {
            source: swarmjanitor::lookloop::LookSource::new(facts, uid).with_home(home.clone()),
            all: &mut all,
        }),
        owners: home
            .as_deref()
            .map(|h| swarmjanitor::owners::set::OwnerPaths {
                named: named_settings.clone(),
                ..swarmjanitor::owners::set::OwnerPaths::for_home(h)
            }),
    };
    let report = dir.join(REPORT_FILE);
    let mut kernel = Kernel::default();
    let mut fseventsd_mb = readings::fseventsd_mb;
    let guards = run::GuardJob {
        guards: swarmjanitor::guards::Guards::new(
            swarmjanitor::log::now_ms(),
            swarmjanitor::guards::Marks::default(),
            None,
            dir.join("services-acted.json").exists(),
            0,
        ),
        settings: swarmjanitor::services::settings(
            std::fs::read_to_string(dir.join("services.json"))
                .ok()
                .as_deref(),
            std::env::var("SWARMJANITOR_SERVICES").is_ok_and(|v| v == "off"),
        ),
        dir: dir.clone(),
        app: false,
        // The judge's answer about ending fseventsd is not read in preview: the guard keeps it.
        verdict: swarmjanitor::fseventsd::Verdict::Keep,
        mb: &mut fseventsd_mb,
    };
    let watching = run::WatchJob {
        source: &mut kernel,
        guards: Some(guards),
    };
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
            Some(watching),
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
    // The desktop app's session records are watched at file level too, so a look reads one again only when it is named.
    let record_dirs: Vec<String> = home
        .as_deref()
        .map(|h| swarmjanitor::lookread::SessionPaths::under(h).sessions_dir)
        .map(|d| swarmjanitor::owners::desktop::app_folder_copies(&d))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .filter_map(|d| d.to_str().map(str::to_string))
        .collect();
    let mut watched = roots.clone();
    watched.extend(history.iter().cloned());
    watched.extend(record_dirs.iter().cloned());
    let mut file_roots: Vec<String> = history.iter().cloned().collect();
    file_roots.extend(record_dirs.iter().cloned());
    let streaming = swarmjanitor::start_events_with_files(&watched, &file_roots);
    let transcripts = history.as_deref().filter(|_| streaming).map(|h| {
        let list = dir.join("transcripts.list");
        let mut t = Transcripts::for_loop(h, list.to_str());
        t.attach_file_events();
        t.keep_answers();
        std::rc::Rc::new(std::cell::RefCell::new(t))
    });
    // The judge asks the session folders for the owner of each folder the cache did not answer, one look a walk.
    let mut judging = swarmjanitor::lookread::Judging::new(
        swarmjanitor::lookread::SessionPaths::under(home.as_deref().unwrap_or_default()),
        std::env::var("CLAUDE_CONFIG_DIR").ok(),
        uid,
        Some(dir.clone()),
    );
    // The plain-copy finder reads each repository's remote default branch from its .git folder; no program starts.
    let mut memo = swarmjanitor::gitobj::TopMemo::default();
    let mut top = |repo: &str| memo.names(repo);
    // The preview's question to the transcript reader: how many transcripts name a probe session.
    let mut ask = |t: &mut Transcripts| t.short_scratches_of("probe", &[]).1.len();
    // The registered rules are not ported, so the rules print is the empty list and a boot minute of 0 (the judge's
    // boot time is left at 0 too). It differs from Node's print, so Node's keeps are asked again, never trusted.
    let mut look_rules = || "[[],0]".to_string();
    let reader = transcripts.clone();
    if let Some(t) = &transcripts {
        judging = judging.with_transcripts(t.clone());
    }
    if streaming {
        judging = judging.with_record_events(record_dirs.clone());
    }
    let job = run::WalkJob {
        roots,
        top_names: Some(&mut top),
        every_turns: WALK_EVERY_S,
        cache_file: Some(dir.join("cache.json")),
        owns_cache: own_cache,
        look: own_cache.then(|| look_spec(&dir)),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: if streaming { Some(&mut events) } else { None },
        judge: Some(&mut judging),
        transcripts,
        ask: Some(run::TranscriptAsk {
            every_turns: TRANSCRIPT_EVERY_S,
            ask: &mut ask,
        }),
        look_rules: Some(&mut look_rules),
        scratch_root: Some(run::scratch_root()),
    };
    // The transcript owner pass takes the history stream each turn and refreshes the reader when it named something.
    let mut history_events = || swarmjanitor::take_history_dirty();
    let mut refresh = || reader.as_ref().map_or(0, |t| t.borrow_mut().refresh());
    let tjob = match history.as_deref() {
        Some(h) if reader.is_some() && swarmjanitor::start_history_events(h) => {
            Some(run::TranscriptJob {
                events: &mut history_events,
                refresh: &mut refresh,
            })
        }
        _ => None,
    };
    // The session marks of the user's own processes, read from the kernel (`owners::session_marks`; no `ps` starts).
    // It asks how many processes carry a mark; the judge's owner answer is the next step.
    let mut marks = || {
        let mut list = readings::processes_where(&|_| true);
        list.retain(|p| p.uid == uid);
        swarmjanitor::owners::session_marks(&list).len()
    };
    let owner_jobs = vec![run::OwnerJob {
        name: "process",
        every_turns: swarmjanitor::consts::DESKTOP_PASS_EVERY_S,
        pass: &mut marks,
    }];
    run::run_all(
        &mut log,
        turns,
        wait,
        Some(job),
        Some(procs),
        Some(spell),
        owner_jobs,
        tjob,
        Some(&report),
        Some(watching),
    );
}

/// One command of the table in `cli.rs`: prints its answer and gives its exit code. The settings folder is
/// `$HOME/.swarmjanitor`, as for the Node build.
fn command(args: &[String]) -> i32 {
    let home = std::env::var("HOME").ok();
    let Some(dir) = settings::settings_dir(None, home.as_deref()) else {
        eprintln!("swarmjanitor: no settings folder: set HOME");
        return 2;
    };
    let ctx = swarmjanitor::cli::Ctx {
        dir: &dir,
        now_ms: swarmjanitor::log::now_ms(),
        metrics_env_off: std::env::var("SWARMJANITOR_METRICS").is_ok_and(|v| v == "off"),
        ppid: swarmjanitor::parent_pid(),
    };
    let (mut out, mut err) = (String::new(), String::new());
    let code = swarmjanitor::cli::dispatch(args, &ctx, &mut out, &mut err);
    print!("{out}");
    eprint!("{err}");
    code
}

/// The walk roots Node keeps in the first line of its cache (`roots.list`); none when the file or the key is missing.
fn cached_roots(file: &std::path::Path) -> Vec<String> {
    swarmjanitor::cachefile::read_head(file)
        .and_then(|c| {
            let (_, roots) = c.head.into_iter().find(|(k, _)| k == "roots")?;
            match roots.get("list")? {
                swarmjanitor::json::Json::Arr(l) => Some(
                    l.iter()
                        .filter_map(|r| r.as_str().map(String::from))
                        .collect(),
                ),
                _ => None,
            }
        })
        .unwrap_or_default()
}

fn usage(log: &mut Log<std::io::Stdout>, why: &str) {
    log.write(&[("engine", Value::Str("rust")), ("error", Value::Str(why))]);
    std::process::exit(2);
}

/// The look of the loop's own judge as the cache records it: an owner list and a process list, the rules as
/// `rules.json` left them at start, and the boot minute of the machine, so the print equals the one the Node loop
/// makes on the same machine and each engine reuses the look keeps of the other.
fn look_spec(dir: &std::path::Path) -> run::LookSpec {
    let user = std::fs::read_to_string(dir.join("rules.json"))
        .ok()
        .and_then(|t| swarmjanitor::json::parse(&t));
    let (entries, _) = swarmjanitor::rules::folder_entries(user.as_ref());
    run::LookSpec {
        print: swarmjanitor::lookprint::node_equal_print(
            &entries,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
            swarmjanitor::sys::boot_ms().map(|b| b / 1000),
        ),
        low: false,
    }
}
