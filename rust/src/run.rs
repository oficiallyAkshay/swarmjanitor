//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk rests while memory is hot (the job's `hot`). None of the parts may end a process or
//! remove a folder. The Node engine's `cache.json` is read, and rewritten a line at a time after each walk to keep only
//! the verdicts of the repositories the walk found.

use crate::cachefile::{read_verdicts, rewrite_keeping};
use crate::consts::VERSION;
use crate::events::Dirty;
use crate::find::find_code_repos;
use crate::judge::{judge_with, Look};
use crate::log::{Log, Value};
use crate::owners::OwnerSet;
use crate::report::Report;
use crate::slow::{slow_pass, Candidate};
use crate::spell::{open_text, parse_open, Closed, Open, Spells};
use crate::spellfile;
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, Verdict};
use crate::walk::{Pacer, Walker};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The disk walk as a job of the loop. `hot` says memory is hot and `rest` waits one rest; the caller gives both, so a
/// test runs with no clock and the engine gives the Mac's pressure level.
pub struct WalkJob<'a> {
    pub roots: Vec<String>,
    /// Turns between two walks (`WALK_EVERY_S` of one-second turns).
    pub every_turns: u64,
    /// The Node engine's `cache.json`, read for the verdicts the slow pass may reuse.
    pub cache_file: Option<PathBuf>,
    pub hot: &'a mut dyn FnMut() -> bool,
    /// The Mac's memory pressure level (1, 2 or 4); a change of it is logged as one `pressure` line.
    pub level: &'a mut dyn FnMut() -> Option<i32>,
    pub rest: &'a mut dyn FnMut(),
    /// The file event stream: gives the folders it named since the last call. With it, the turns between two walks
    /// feed `Walker::apply`; a lost event runs one full pass. `None` keeps the timed walk alone.
    pub events: Option<&'a mut dyn FnMut() -> Dirty>,
    /// The desktop and headless readers, the boards and the owner commands of `settings.json`, asked for each folder the slow pass
    /// asks about. `None` asks no one: every owner is then unknown.
    pub owners: Option<&'a OwnerSet>,
    /// The transcript reader, fed by the same stream: it gets the folders named, or the loss of events. Its folders
    /// are read in event mode (`attach_events`), so the caller attaches it before the loop.
    pub transcripts: Option<&'a mut crate::owners::transcripts::Transcripts>,
}

/// The process list as a job of the loop: every `every_turns` turns it asks the kernel for the processes `rule`
/// accepts (it never builds the others) and logs one `processes` line. `read` gives the list; the caller passes
/// `readings::processes_where` with the candidate rule, and a test passes a fixed list.
pub struct ProcessJob<'a> {
    pub every_turns: u64,
    pub read: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The handler of a memory pressure change: logs one `pressure` line with the level name. `last` is the level
/// logged before; a first normal reading and a repeat of the last level log nothing. Gives the level to keep.
pub fn pressure_event<W: Write>(log: &mut Log<W>, last: i32, level: Option<i32>) -> i32 {
    let Some(now) = level else { return last };
    if now == last {
        return last;
    }
    let name = match now {
        1 => "normal",
        2 => "warn",
        4 => "critical",
        _ => "unknown",
    };
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("pressure")),
        ("level", Value::Str(name)),
    ]);
    now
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
    let judged = judge_asked(&slow.asked, job.owners, &|| {
        crate::readings::processes_where(&|_| true)
            .iter()
            .map(|p| p.pid)
            .collect()
    });
    // A walk that found nothing (a root that could not be read) never empties the cache.
    let rewrite = match job.cache_file.as_deref() {
        Some(file) if !repos.found.is_empty() => {
            let found: HashSet<String> = repos.found.iter().cloned().collect();
            rewrite_keeping(file, &found)
        }
        _ => None,
    };
    let (kept, dropped) = rewrite.map_or((0, 0), |r| (r.kept, r.dropped));
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("walk")),
        ("folders", Value::Int(folders as i64)),
        ("opened", Value::Int(opened as i64)),
        ("changed", Value::Int(changed as i64)),
        ("cacheVerdicts", Value::Int(known as i64)),
        ("cacheKept", Value::Int(kept as i64)),
        ("cacheDropped", Value::Int(dropped as i64)),
        ("candidates", Value::Int(slow.candidates as i64)),
        ("cached", Value::Int(slow.cached as i64)),
        ("checked", Value::Int(slow.checked as i64)),
        ("differs", Value::Int(slow.differs as i64)),
        ("judged", Value::Int(judged.judged as i64)),
        ("owned", Value::Int(judged.owned as i64)),
        ("kept", Value::Int(judged.kept as i64)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// What the judge made of the folders the slow pass asked about.
#[derive(Debug, Default, PartialEq, Eq)]
struct Judged {
    judged: usize,
    /// Folders whose owner an extra reader named (alive or over); the rest are unknown.
    owned: usize,
    kept: usize,
}

/// Asks the owner readers, then the judge, for each folder the slow pass asked about. The judge takes no look here, so
/// it keeps every folder and says so; nothing is removed. A folder that cannot be read is not asked.
fn judge_asked(
    asked: &[String],
    owners: Option<&OwnerSet>,
    running_pids: &dyn Fn() -> HashSet<i32>,
) -> Judged {
    let none = OwnerSet::new(Default::default(), None);
    let owners = owners.unwrap_or(&none);
    // A process runs when the kernel lists it; the list is read once for the look, and only when a reader needs it.
    let running: HashSet<i32> = if asked.is_empty() || !owners.has_paths() {
        HashSet::new()
    } else {
        running_pids()
    };
    let mut look_of = owners.look(&|pid| running.contains(&pid));
    let look = Look::default();
    let mut out = Judged::default();
    for path in asked {
        let Ok(m) = std::fs::metadata(path) else {
            continue;
        };
        let folder = Folder {
            path: path.clone(),
            mtime_ms: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64),
            size_bytes: m.len(),
        };
        let owner = look_of.owner_of_folder(&folder);
        out.owned += usize::from(matches!(
            owner,
            OwnerAnswer::Mine { .. } | OwnerAnswer::Over { .. }
        ));
        let verdict = judge_with(&Item::Folder(folder, owner, GitAnswer::Unknown), &look);
        out.judged += 1;
        out.kept += usize::from(matches!(verdict, Verdict::Keep(_)));
    }
    out
}

/// One turn between two walks, fed by the event stream: `Walker::apply` over the folders named, or one full pass when
/// events were lost. Logs one `events` line, only when the stream named something.
fn events_once<W: Write>(log: &mut Log<W>, walker: &mut Walker, job: &mut WalkJob) {
    let Some(source) = job.events.as_mut() else {
        return;
    };
    let dirty = source();
    if dirty.folders.is_empty() && !dirty.rescan {
        return;
    }
    if let Some(t) = job.transcripts.as_mut() {
        if dirty.rescan {
            t.events_lost();
        } else {
            t.note_dirty(&dirty.folders);
        }
    }
    let cpu0 = crate::cpu_ms();
    let (mut folders, mut opened, mut changed) = (0, 0, 0);
    for root in &job.roots {
        let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
        let pass = if dirty.rescan {
            walker.pass(root, &mut pacer)
        } else {
            walker.apply(root, &dirty.folders, &mut pacer)
        };
        folders += pass.folders;
        opened += pass.opened;
        changed += pass.changed.len();
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("events")),
        ("named", Value::Int(dirty.folders.len() as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("folders", Value::Int(folders as i64)),
        ("opened", Value::Int(opened as i64)),
        ("changed", Value::Int(changed as i64)),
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
    run_spells(log, turns, wait, job, None)
}

/// The memory spell as a job of the loop: `dir` is the settings folder that holds `spell.json`, and `level` reads the
/// kernel's pressure level (2 warn, 4 critical) once each turn.
pub struct SpellJob<'a> {
    pub dir: PathBuf,
    pub level: &'a mut dyn FnMut() -> Option<i32>,
}

fn log_spell<W: Write>(log: &mut Log<W>, c: &Closed) {
    let mut fields = vec![
        ("engine", Value::Str("rust")),
        ("event", Value::Str("memorySpell")),
        ("start", Value::Int(c.start)),
        ("end", Value::Int(c.end)),
        ("sec", Value::Int((c.end - c.start + 500) / 1000)),
        ("peak", Value::Str(&c.peak)),
    ];
    if let Some(cut) = c.cut {
        fields.push(("cut", Value::Str(cut)));
    }
    log.write(&fields);
}

/// As `run_with`, with the memory spell when `spell` is given: a spell open at the stop is kept in `spell.json` and the
/// next start goes on with it, as the Node engine does.
pub fn run_spells<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    job: Option<WalkJob>,
    spell: Option<SpellJob>,
) -> u64 {
    run_jobs(log, turns, wait, job, None, spell, None)
}

/// As `run_spells`, and the process list job when `procs` is given, and rewrites `rust-report.json` at `report_file`
/// after each turn when it is given.
pub fn run_jobs<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    mut procs: Option<ProcessJob>,
    mut spell: Option<SpellJob>,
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
    let mut spells = Spells::default();
    let mut carried: Option<Open> = spell
        .as_ref()
        .and_then(|s| spellfile::take(&s.dir))
        .and_then(|text| parse_open(&text));
    let mut last_level = 1;
    let mut report = Report::default();
    while turns.is_none_or(|n| done < n) {
        if let Some(j) = job.as_mut() {
            last_level = pressure_event(log, last_level, (j.level)());
            if done % j.every_turns.max(1) == 0 {
                walk_once(log, &mut walker, j, &mut report);
            } else {
                events_once(log, &mut walker, j);
            }
        }
        if let Some(p) = procs.as_mut() {
            if done % p.every_turns.max(1) == 0 {
                let cpu0 = crate::cpu_ms();
                let list = (p.read)();
                log.write(&[
                    ("engine", Value::Str("rust")),
                    ("event", Value::Str("processes")),
                    ("candidates", Value::Int(list.len() as i64)),
                    ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
                ]);
            }
        }
        if let Some(s) = spell.as_mut() {
            if let Some(c) = spells.update((s.level)(), now_ms(), &mut carried) {
                log_spell(log, &c);
            }
        }
        std::thread::sleep(wait);
        done += 1;
        report.turns = done;
        if let Some(file) = report_file {
            report.write(file, now_ms());
        }
    }
    if let Some(s) = spell.as_ref() {
        let now = now_ms();
        // A spell still carried (no reading came) is kept as it was; an open one was hot up to the stop.
        let text = spells
            .stop_text(now)
            .or_else(|| carried.as_ref().map(|c| open_text(c, c.last_hot)));
        if let Some(text) = text {
            let _ = spellfile::save(&s.dir, &text);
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
    use crate::owners::{NamedOwners, OwnerPaths};
    use crate::settings::OwnerSettings;

    #[test]
    fn the_slow_pass_asks_the_named_owners_and_the_judge_for_each_folder_it_asked_about() {
        let dir = std::env::temp_dir().join(format!("sj-rs-judge-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let asked = vec![path, "/no/such/folder".to_string()];
        // No reader named: the owner is unknown, the judge keeps the folder, and the missing folder is not asked.
        let none = judge_asked(&asked, None, &HashSet::new);
        assert_eq!(
            none,
            Judged {
                judged: 1,
                owned: 0,
                kept: 1
            }
        );
        // An owner command that says its session is not over: the owner is known and the folder is kept.
        let named = NamedOwners::new(&OwnerSettings {
            owner_commands: vec![vec!["/bin/echo".to_string(), "no".to_string()]],
            ..OwnerSettings::default()
        });
        // `echo no <path>` prints "no <path>", which is no answer: the reader fails and the owner stays unknown.
        assert_eq!(
            judge_asked(&asked, Some(&OwnerSet::new(named, None)), &HashSet::new).owned,
            0
        );
        let script = dir.join("owner.sh");
        std::fs::write(&script, "#!/bin/sh\necho no\n").unwrap();
        let named = NamedOwners::new(&OwnerSettings {
            owner_commands: vec![vec![
                "/bin/sh".to_string(),
                script.to_string_lossy().into_owned(),
            ]],
            ..OwnerSettings::default()
        });
        assert_eq!(
            judge_asked(&asked, Some(&OwnerSet::new(named, None)), &HashSet::new),
            Judged {
                judged: 1,
                owned: 1,
                kept: 1
            }
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_desktop_and_headless_readers_join_the_set_the_judge_is_asked_with() {
        let root = std::env::temp_dir().join(format!("sj-rs-owner-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        let r = root.to_string_lossy().into_owned();
        let record = format!(
            "{{\"pid\":{},\"sessionId\":\"s1\",\"cwd\":\"{r}/work\"}}",
            std::process::id()
        );
        std::fs::write(root.join("sessions/1.json"), record).unwrap();
        let paths = OwnerPaths {
            sessions_dir: format!("{r}/none"),
            registry: None,
            headless_dir: format!("{r}/sessions"),
            history_dir: format!("{r}/history"),
        };
        let asked = vec![format!("{r}/work")];
        let set = OwnerSet::new(NamedOwners::default(), Some(paths));
        // A running session works inside the folder: the headless reader names its owner.
        assert_eq!(
            judge_asked(&asked, Some(&set), &|| HashSet::from([
                std::process::id() as i32
            ]))
            .owned,
            1
        );
        // The session's process is gone: nothing names the folder.
        assert_eq!(judge_asked(&asked, Some(&set), &HashSet::new).owned, 0);
        // The same folder with no reader paths has no known owner.
        let plain = OwnerSet::new(NamedOwners::default(), None);
        assert_eq!(judge_asked(&asked, Some(&plain), &HashSet::new).owned, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_process_job_logs_the_candidates_every_its_turns() {
        let mut log = Log::new(Vec::new());
        let mut read = || vec![crate::types::Process::default(); 2];
        let procs = ProcessJob {
            every_turns: 2,
            read: &mut read,
        };
        run_jobs(
            &mut log,
            Some(4),
            Duration::ZERO,
            None,
            Some(procs),
            None,
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"event\":\"processes\"").count(), 2);
        assert!(text.contains("\"candidates\":2"));
    }

    #[test]
    fn the_empty_loop_logs_start_and_stop_and_counts_its_turns() {
        let mut log = Log::new(Vec::new());
        assert_eq!(run(&mut log, Some(3), Duration::ZERO), 3);
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\"turns\":3"));
    }

    #[test]
    fn turns_between_walks_feed_apply_from_the_event_stream() {
        let root = std::env::temp_dir().join(format!("sj-run-ev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut turn = 0;
        let (a, rr) = (root.join("a"), r.clone());
        let mut events = move || {
            turn += 1;
            match turn {
                // Turn 2: a folder appears and the stream names its parent. Turn 3: lost events.
                1 => {
                    std::fs::create_dir(a.join("n")).unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                    }
                }
                2 => Dirty {
                    folders: vec![],
                    rescan: true,
                },
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            owners: None,
            transcripts: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(4), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| l.contains("\"events\"")).collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("\"named\":1") && lines[0].contains("\"rescan\":false"));
        assert!(lines[0].contains("\"folders\":3") && lines[0].contains("\"opened\":2"));
        assert!(lines[1].contains("\"rescan\":true"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_event_stream_also_feeds_the_transcript_reader() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::write(root.join("a/s1.jsonl"), "{}\n").unwrap();
        let r = root.to_str().unwrap().to_string();
        let mut t = Transcripts::new(&r, None);
        t.attach_events();
        assert!(t.short_scratches_of("s1", &[]).1.is_empty());
        let first = t.folders_read;
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut turn = 0;
        let rr = r.clone();
        let mut events = move || {
            turn += 1;
            match turn {
                1 => {
                    std::thread::sleep(Duration::from_millis(30));
                    std::fs::write(std::path::Path::new(&rr).join("a/s2.jsonl"), "{}\n").unwrap();
                    Dirty {
                        folders: vec![format!("{rr}/a")],
                        rescan: false,
                    }
                }
                _ => Dirty::default(),
            }
        };
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: Some(&mut events),
            owners: None,
            transcripts: Some(&mut t),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        t.end_look();
        let _ = t.short_scratches_of("s2", &[]);
        assert_eq!(
            t.folders_read,
            first + 1,
            "only the folder the stream named is read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_made_up_pressure_event_logs_one_line_with_time_and_level() {
        let mut log = Log::new(Vec::new());
        let mut last = 1;
        for level in [Some(1), Some(2), Some(2), None, Some(4), Some(1)] {
            last = pressure_event(&mut log, last, level);
        }
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("{\"at\":\"20"));
        assert!(lines[0].contains("\"event\":\"pressure\",\"level\":\"warn\""));
        assert!(lines[1].contains("\"level\":\"critical\""));
        assert!(lines[2].contains("\"level\":\"normal\""));
    }
}
