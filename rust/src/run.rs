//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk rests while memory is hot (the job's `hot`). None of the parts may end a process or
//! remove a folder. The Node engine's `cache.json` is read, and rewritten a line at a time after each walk to keep only
//! the verdicts of the repositories the walk found.

use crate::cachefile::{read_verdicts, rewrite_keeping};
use crate::consts::VERSION;
use crate::events::Dirty;
use crate::find::find_code_repos;
use crate::log::{Log, Value};
use crate::report::Report;
use crate::slow::{slow_pass, Candidate};
use crate::spell::{open_text, parse_open, Closed, Open, Spells};
use crate::spellfile;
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
}

/// The transcript reader as a job of the loop. Each turn takes what the file event stream named (`events`) and feeds it
/// to `history`; every `every_turns` turns the loop asks the reader one question through `ask` (it gives how many
/// answers it got) and logs one `transcripts` line. A folder the stream did not name is not looked at again.
pub struct TranscriptJob<'a> {
    pub every_turns: u64,
    pub history: &'a mut crate::owners::transcripts::Transcripts,
    pub events: &'a mut dyn FnMut() -> Dirty,
    pub ask: &'a mut dyn FnMut(&mut crate::owners::transcripts::Transcripts) -> usize,
}

/// One turn of the transcript job; `done` is the turn's number, counted from 0.
pub fn transcript_turn<W: Write>(log: &mut Log<W>, job: &mut TranscriptJob, done: u64) {
    let cpu0 = crate::cpu_ms();
    let dirty = (job.events)();
    let named = job.history.apply_events(&dirty.folders, dirty.rescan);
    if !done.is_multiple_of(job.every_turns.max(1)) {
        return;
    }
    let (stat0, read0) = (job.history.folders_stat, job.history.folders_read);
    let answers = (job.ask)(job.history);
    job.history.end_look();
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("transcripts")),
        ("named", Value::Int(named as i64)),
        ("rescan", Value::Bool(dirty.rescan)),
        ("answers", Value::Int(answers as i64)),
        (
            "stat",
            Value::Int((job.history.folders_stat - stat0) as i64),
        ),
        (
            "opened",
            Value::Int((job.history.folders_read - read0) as i64),
        ),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
}

/// Runs `turns` turns of the transcript job alone, each `wait` long, and logs a start and a stop line.
pub fn run_transcripts<W: Write>(
    log: &mut Log<W>,
    turns: u64,
    wait: Duration,
    job: &mut TranscriptJob,
) {
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("start")),
        ("version", Value::Str(VERSION)),
        ("preview", Value::Bool(true)),
    ]);
    job.history.feed_on();
    for done in 0..turns {
        transcript_turn(log, job, done);
        std::thread::sleep(wait);
    }
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("stop")),
        ("turns", Value::Int(turns as i64)),
    ]);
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
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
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
    run_jobs(log, turns, wait, job, None, spell, None, None)
}

/// As `run_spells`, and the process list job when `procs` is given, the transcript job when `transcripts` is given, and rewrites `rust-report.json` at `report_file`
/// after each turn when it is given.
#[allow(clippy::too_many_arguments)] // one optional job each, as the loop's parts are separate
pub fn run_jobs<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    mut procs: Option<ProcessJob>,
    mut spell: Option<SpellJob>,
    mut transcripts: Option<TranscriptJob>,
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
    if let Some(t) = transcripts.as_mut() {
        t.history.feed_on();
    }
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
        if let Some(t) = transcripts.as_mut() {
            transcript_turn(log, t, done);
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
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(text.matches("\"event\":\"processes\"").count(), 2);
        assert!(text.contains("\"candidates\":2"));
    }

    #[test]
    fn run_jobs_runs_the_transcript_job_beside_the_process_job() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-jobs-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("-code-a")).unwrap();
        let mut history = Transcripts::new(root.to_str().unwrap(), None);
        let mut events = Dirty::default;
        let mut ask = |_: &mut Transcripts| 7;
        let job = TranscriptJob {
            every_turns: 2,
            history: &mut history,
            events: &mut events,
            ask: &mut ask,
        };
        let mut log = Log::new(Vec::new());
        run_jobs(
            &mut log,
            Some(4),
            Duration::ZERO,
            None,
            None,
            None,
            Some(job),
            None,
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        assert_eq!(
            text.matches("\"event\":\"transcripts\"").count(),
            2,
            "{text}"
        );
        assert!(text.contains("\"answers\":7"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loop_turn_asks_the_transcript_reader_and_looks_only_at_the_folders_the_stream_named() {
        use crate::owners::transcripts::Transcripts;
        let root = std::env::temp_dir().join(format!("sj-run-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("-code-a"), root.join("-code-b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("s1.jsonl"), "{\"sessionId\":\"s1\"}\n").unwrap();
        let h = root.to_str().unwrap().to_string();
        let mut history = Transcripts::new(&h, None);
        let (mut turn, bb) = (0, b.to_str().unwrap().to_string());

        let mut events = move || {
            turn += 1;
            match turn {
                // Turn 2: a new transcript in `-code-b`, and the stream names it. Turn 3: lost events.
                2 => {
                    std::fs::write(std::path::Path::new(&bb).join("s2.jsonl"), "{}\n").unwrap();
                    Dirty {
                        folders: vec![bb.clone()],
                        rescan: false,
                    }
                }
                3 => Dirty {
                    folders: vec![],
                    rescan: true,
                },
                _ => Dirty::default(),
            }
        };
        let mut ask = |t: &mut Transcripts| {
            t.short_scratches_of("s1", &[]).1.len() + t.short_scratches_of("s2", &[]).1.len()
        };
        let mut job = TranscriptJob {
            every_turns: 1,
            history: &mut history,
            events: &mut events,
            ask: &mut ask,
        };
        let mut log = Log::new(Vec::new());
        run_transcripts(&mut log, 4, Duration::ZERO, &mut job);
        let text = String::from_utf8(log.into_inner()).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"transcripts\""))
            .collect();
        assert_eq!(lines.len(), 4, "{text}");
        // Turn 1: the first look stats the root and both folders.
        assert!(lines[0].contains("\"stat\":3"), "{}", lines[0]);
        // Turn 2: only the folder the stream named is looked at, and the new file is seen.
        assert!(
            lines[1].contains("\"named\":1") && lines[1].contains("\"stat\":1"),
            "{}",
            lines[1]
        );
        // Turn 3: lost events, one full look of every folder.
        assert!(
            lines[2].contains("\"rescan\":true") && lines[2].contains("\"stat\":3"),
            "{}",
            lines[2]
        );
        // Turn 4: quiet, no folder looked at.
        assert!(lines[3].contains("\"stat\":0"), "{}", lines[3]);
        let _ = std::fs::remove_dir_all(&root);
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
