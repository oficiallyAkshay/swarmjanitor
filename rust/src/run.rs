//! The run loop. Each turn waits one watch (one second). With a `WalkJob` the loop also runs the disk walk at its
//! first turn and then every `every_turns` turns, and the slow pass over the repositories the finder names, and logs
//! what each found. The walk rests while memory is hot (the job's `hot`). None of the parts may end a process or
//! remove a folder. The Node engine's `cache.json` is read, and written only when the job says the Rust engine owns
//! the file (`owns_cache`, for the day it replaces Node) and has a look of its own to judge with. After each walk the
//! file is rewritten a line at a time to keep only the verdicts of the repositories the walk found.

use crate::cache::{record_judged, Hit, OwnKeep, Verdicts};
use crate::cachefile::{read_cache, read_head, read_verdicts, rewrite_keeping_with, write_cache};
use crate::consts::VERSION;
use crate::events::Dirty;
use crate::find::find_code_repos;
use crate::judge::{judge_with, lifts_at, Look as JudgeLook};
use crate::log::{Log, Value};
use crate::report::Report;
use crate::slow::{slow_pass_with, Candidate, Look};
use crate::spell::{open_text, parse_open, Closed, Open, Spells};
use crate::spellfile;
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, Verdict};
use crate::walk::{Pacer, Walker};
use std::hash::{Hash, Hasher};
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
    /// The look the judge answers with. `None` asks with an empty look, which keeps every item and is never written.
    pub look: Option<JudgeLook>,
    /// The Rust engine owns `cache.json` (it has replaced Node): the keeps the judge gives are written to it in
    /// format 4, and only with a look that was read. `false` while Node runs: the file is read and never written.
    pub owns_cache: bool,
    /// The judge for the folders the slow pass asks about; `None` leaves them asked and not judged.
    pub judge: Option<&'a mut dyn Judge>,
    /// The transcript reader, fed by the same stream: it gets the folders named, or the loss of events. Its folders
    /// are read in event mode (`attach_events`), so the caller attaches it before the loop.
    pub transcripts:
        Option<std::rc::Rc<std::cell::RefCell<crate::owners::transcripts::Transcripts>>>,
    /// The JSON text of the walk's rules print (Node's `lookRules`), read once for each walk. With it the slow pass
    /// reuses the cache's look keeps that were found under the same look; `None` reuses only keeps of the item's own.
    pub look_rules: Option<&'a mut dyn FnMut() -> String>,
}

/// The judge as a job of a walk. `begin` takes one look at the machine when a walk has folders to judge; `ask` gives
/// the verdict for one folder. The verdicts are counted and logged, never acted on.
pub trait Judge {
    fn begin(&mut self);
    fn ask(&mut self, path: &str) -> Verdict;
    /// The print of the look this walk would judge under (`lookPrint`), taking the look now; `None` when the judge has
    /// no look. The slow pass reuses a look keep only under the same print, so a different print costs a question and
    /// never removes anything. The look taken here answers the next `begin`.
    fn look_print(&mut self) -> Option<String> {
        None
    }
    /// What changes when the folder changes, read for a keep worth caching; `None` when it cannot be read.
    fn print(&mut self, path: &str) -> Option<String> {
        crate::lookread::folder_print(path)
    }
}

/// The process list as a job of the loop: every `every_turns` turns it asks the kernel for the processes `rule`
/// accepts (it never builds the others) and logs one `processes` line. `read` gives the list; the caller passes
/// `readings::processes_where` with the candidate rule, and a test passes a fixed list.
pub struct ProcessJob<'a> {
    pub every_turns: u64,
    pub read: &'a mut dyn FnMut() -> Vec<crate::types::Process>,
}

/// The full folder questions as a job of the loop. After each walk, the folders the slow pass had to ask about are
/// judged: `look` reads the machine once for the turn (working folders, open files, processes, protected list, file
/// flags), `owner` and `git` answer for each folder, and `judge_folder` gives the verdict. One `folders` line is logged.
/// A verdict is only counted: this preview never removes a folder.
pub struct FolderJob<'a> {
    pub look: &'a mut dyn FnMut() -> crate::judge::Look,
    pub owner: &'a mut dyn FnMut(&crate::types::Folder) -> crate::types::OwnerAnswer,
    pub git: &'a mut dyn FnMut(&crate::types::Folder) -> crate::types::GitAnswer,
}

/// Asks the full folder questions of `paths` and logs the count of keeps and of removes it would say.
fn folders_once<W: Write>(
    log: &mut Log<W>,
    job: &mut FolderJob,
    paths: &[String],
    report: &mut Report,
) {
    if paths.is_empty() {
        return;
    }
    let cpu0 = crate::cpu_ms();
    let mut look = (job.look)();
    let (mut keeps, mut removes) = (0, 0);
    for path in paths {
        let (mtime_ms, size_bytes) = std::fs::symlink_metadata(path)
            .map(|m| {
                use std::os::unix::fs::MetadataExt;
                (m.mtime() * 1000, m.size())
            })
            .unwrap_or((0, 0));
        let f = crate::types::Folder {
            path: path.clone(),
            mtime_ms,
            size_bytes,
        };
        let owner = (job.owner)(&f);
        // The file flags are read for each folder, as `lookread::judge_folder` does.
        look.system_flagged = crate::lookread::flagged_in(path);
        let git = (job.git)(&f);
        if crate::judge::judge_folder(&f, &owner, git, &look).is_keep() {
            keeps += 1;
        } else {
            removes += 1;
        }
    }
    report.judged += paths.len() as u64;
    log.write(&[
        ("engine", Value::Str("rust")),
        ("event", Value::Str("folders")),
        ("asked", Value::Int(paths.len() as i64)),
        ("keeps", Value::Int(keeps)),
        ("wouldRemove", Value::Int(removes)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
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

/// A 64-bit hash of a path, for the set of repositories the walk found.
fn path_hash(p: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.hash(&mut h);
    h.finish()
}

/// One walk: the folder-time pass over each root, then the slow pass over the repositories found, against the cached
/// verdicts. Logs one `walk` line.
fn walk_once<W: Write>(
    log: &mut Log<W>,
    walker: &mut Walker,
    job: &mut WalkJob,
    report: &mut Report,
    keep_asked: bool,
) -> Vec<String> {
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
    let writes = job.owns_cache && job.look.as_ref().is_some_and(|l| l.read);
    // The whole file is read only when this loop writes it back; else its verdicts are streamed.
    let mut cache = if writes {
        job.cache_file
            .as_deref()
            .and_then(read_cache)
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let mut verdicts = if writes {
        std::mem::take(&mut cache.verdicts)
    } else {
        job.cache_file
            .as_deref()
            .and_then(read_verdicts)
            .unwrap_or_default()
    };
    let known = verdicts.len();
    let now = now_ms();
    let candidates = repos.found.iter().map(|p| {
        let own = p.clone();
        Candidate {
            path: p.clone(),
            print: Box::new(move || crate::lookread::folder_print(&own)),
        }
    });
    // The look keeps of the cache answer only under this walk's own look: it is taken (once) only when the cache holds keeps.
    let keeps = job
        .cache_file
        .as_deref()
        .and_then(crate::cachefile::read_head)
        .map(|c| c.keeps())
        .unwrap_or_default();
    let print = if keeps.is_empty() {
        None
    } else {
        job.judge.as_deref_mut().and_then(|j| j.look_print())
    };
    // The rule registry is not ported: no item has a rule here, so only a keep found with no rule answers.
    let no_rule = |_: &str| None;
    let judge_look = print.as_deref().map(|p| Look {
        look: p,
        keeps: &keeps,
        low: false,
        rule_of: &no_rule,
    });
    let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
    // The walk's look: the print of what the look could read and of the rules, and the keeps the cache holds. A rule
    // is not named for an item (the registered rules are not ported), so only keeps found with no rule answer.
    let rules_look = job.look_rules.as_deref_mut().map(|f| {
        let print = crate::lookprint::look_print(
            job.judge.is_some(),
            job.judge.is_some(),
            Some(f().as_str()),
            false,
        );
        let keeps = job
            .cache_file
            .as_deref()
            .and_then(read_head)
            .map(|c| c.keeps())
            .unwrap_or_default();
        (print, keeps)
    });
    let look = rules_look
        .as_ref()
        .map(|(print, keeps)| Look {
            look: print,
            keeps,
            low: false,
            rule_of: &no_rule,
        })
        .or(judge_look);
    let mut slow = slow_pass_with(candidates, &mut verdicts, now, &mut pacer, look.as_ref());
    let own = judge_asked(&slow.asked, job.look.as_ref(), now, &mut verdicts);
    if writes {
        if let Some(file) = job.cache_file.as_deref() {
            cache.verdicts = std::mem::take(&mut verdicts);
            let _ = write_cache(file, &cache);
        }
    }
    // The cached verdicts and the look's keeps are not needed again in this walk: freed before the rewrite reads the
    // file a line at a time.
    drop(verdicts);
    drop(cache);
    drop(rules_look);
    report.candidates += slow.candidates as u64;
    report.asked += slow.checked as u64;
    report.differs += slow.differs as u64;
    // The folders the cache did not answer, judged against one look taken now (a keep is the answer when a part of
    // the look cannot be read). Nothing is removed: the counts go in the walk line.
    let (mut judged, mut would_remove, mut kept_by_judge) = (0i64, 0i64, 0i64);
    // The keeps worth caching, written into the cache file with the rewrite.
    let mut recorded = Verdicts::default();
    if let Some(j) = job.judge.as_deref_mut().filter(|_| !slow.asked.is_empty()) {
        j.begin();
        for path in &slow.asked {
            let mut pacer = Pacer::new(&mut *job.hot, &mut *job.rest);
            pacer.before_folder();
            judged += 1;
            let verdict = j.ask(path);
            let print = j.print(path);
            record_judged(&mut recorded, path, &verdict, print, now);
            match verdict {
                Verdict::Remove(_) => would_remove += 1,
                Verdict::Keep(_) => kept_by_judge += 1,
            }
        }
    }
    // A walk that found nothing (a root that could not be read) never empties the cache.
    // The found set is one sorted 64-bit hash for each repository, not its path: the paths, the asked list and the
    // plain folders are freed first, so the rewrite holds 8 bytes for each repository found.
    let any_found = !repos.found.is_empty();
    let mut found: Vec<u64> = repos.found.iter().map(|p| path_hash(p)).collect();
    drop(repos);
    // The asked list is kept only for the loop's folder turn, which judges those folders after this walk.
    if !keep_asked {
        drop(std::mem::take(&mut slow.asked));
    }
    found.sort_unstable();
    found.dedup();
    let rewrite = match job.cache_file.as_deref() {
        Some(file) if any_found => rewrite_keeping_with(
            file,
            |p| found.binary_search(&path_hash(p)).is_ok(),
            &recorded,
        ),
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
        ("judged", Value::Int(judged)),
        ("wouldRemove", Value::Int(would_remove)),
        ("keptByJudge", Value::Int(kept_by_judge)),
        ("ownJudged", Value::Int((own.kept + own.removed) as i64)),
        ("cacheWritten", Value::Bool(writes)),
        ("cpuMs", Value::Int((crate::cpu_ms() - cpu0) as i64)),
    ]);
    slow.asked
}

/// What the judge said for the paths the slow pass asked about.
#[derive(Debug, Default, PartialEq, Eq)]
struct Judged {
    kept: usize,
    removed: usize,
}

/// Asks the judge about each path the slow pass could not answer from the cache. The owner and git answers are
/// `Unknown` (the loop reads neither yet), so the judge keeps what it cannot place. A keep goes into `verdicts` with
/// no print, so the next walk asks again; a remove is only counted, never cached and never acted on.
fn judge_asked(
    asked: &[String],
    look: Option<&JudgeLook>,
    now: i64,
    verdicts: &mut crate::cache::Verdicts,
) -> Judged {
    let empty = JudgeLook::default();
    let look = look.unwrap_or(&empty);
    let mut out = Judged::default();
    for path in asked {
        let meta = std::fs::metadata(path).ok();
        let mtime_ms = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let item = Item::Folder(
            Folder {
                path: path.clone(),
                mtime_ms,
                size_bytes: meta.map(|m| m.len()).unwrap_or(0),
            },
            OwnerAnswer::Unknown,
            GitAnswer::Unknown,
        );
        match judge_with(&item, look) {
            Verdict::Keep(why) => {
                out.kept += 1;
                let until = lifts_at(&item, look).unwrap_or(now);
                verdicts.put(
                    path,
                    Hit::Own(OwnKeep {
                        keep: why,
                        print: String::new(),
                        until,
                        ..OwnKeep::default()
                    }),
                );
            }
            Verdict::Remove(_) => out.removed += 1,
        }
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
    if let Some(t) = job.transcripts.as_ref() {
        let mut t = t.borrow_mut();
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
    run_jobs(log, turns, wait, job, None, spell, None, None)
}

/// As `run_spells`, and the process list job when `procs` is given, and rewrites `rust-report.json` at `report_file`
/// after each turn when it is given. With `folder_job`, the folders each walk asked about get the full folder questions.
#[allow(clippy::too_many_arguments)]
pub fn run_jobs<W: Write>(
    log: &mut Log<W>,
    turns: Option<u64>,
    wait: Duration,
    mut job: Option<WalkJob>,
    mut procs: Option<ProcessJob>,
    mut spell: Option<SpellJob>,
    report_file: Option<&Path>,
    mut folder_job: Option<FolderJob>,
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
                let asked = walk_once(log, &mut walker, j, &mut report, folder_job.is_some());
                if let Some(fj) = folder_job.as_mut() {
                    folders_once(log, fj, &asked, &mut report);
                }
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
    fn the_folder_turn_asks_each_folder_the_walk_could_not_answer() {
        use crate::types::{Folder, GitAnswer, OwnerAnswer};
        let root = std::env::temp_dir().join(format!("sj-run-fj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/.git")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: None,
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
        };
        let mut asked_owner = 0;
        let mut look = || crate::judge::Look {
            read: true,
            ..Default::default()
        };
        let mut owner = |_: &Folder| {
            asked_owner += 1;
            OwnerAnswer::Mine {
                who: "a session".into(),
            }
        };
        let mut git = |_: &Folder| GitAnswer::Clean;
        let fj = FolderJob {
            look: &mut look,
            owner: &mut owner,
            git: &mut git,
        };
        let mut log = Log::new(Vec::new());
        run_jobs(
            &mut log,
            Some(1),
            Duration::ZERO,
            Some(job),
            None,
            None,
            None,
            Some(fj),
        );
        let text = String::from_utf8(log.into_inner()).unwrap();
        let line = text
            .lines()
            .find(|l| l.contains("\"event\":\"folders\""))
            .expect(&text);
        assert!(
            line.contains("\"asked\":1") && line.contains("\"keeps\":1"),
            "{line}"
        );
        assert!(line.contains("\"wouldRemove\":0"));
        assert_eq!(asked_owner, 1);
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
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
            look_rules: None,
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
        let t = std::rc::Rc::new(std::cell::RefCell::new(t));
        assert!(t.borrow_mut().short_scratches_of("s1", &[]).1.is_empty());
        let first = t.borrow().folders_read;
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
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: Some(t.clone()),
            look_rules: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(3), Duration::ZERO, Some(job));
        t.borrow_mut().end_look();
        let _ = t.borrow_mut().short_scratches_of("s2", &[]);
        assert_eq!(
            t.borrow().folders_read,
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

    struct NoAsk;
    impl Judge for NoAsk {
        fn begin(&mut self) {}
        fn ask(&mut self, _: &str) -> Verdict {
            Verdict::keep("asked")
        }
    }

    /// One walk over a root with one repository whose cache entry is a look keep made under `kept_under`; the rules
    /// print of the walk is `[[],0]`. Gives the `walk` line.
    fn walk_with_look_keep(tag: &str, kept_under: &str) -> String {
        let root = std::env::temp_dir().join(format!("sj-run-lk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("r1/.git")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let cache = root.join("cache.json");
        std::fs::write(
            &cache,
            format!(
                "{{\"format\":4,\"keeps\":[{{\"look\":\"{kept_under}\",\"verdict\":\"keep\"}}]}}\n{{{}:{{\"r1\":0}}}}",
                crate::json::Json::Str(r.clone()).render()
            ),
        )
        .unwrap();
        let (mut hot, mut rest, mut level) = (|| false, || (), || None);
        let mut rules = || "[[],0]".to_string();
        let mut judge = NoAsk;
        let job = WalkJob {
            roots: vec![r],
            every_turns: 100,
            cache_file: Some(cache),
            hot: &mut hot,
            rest: &mut rest,
            level: &mut level,
            events: None,
            look: None,
            owns_cache: false,
            judge: Some(&mut judge),
            transcripts: None,
            look_rules: Some(&mut rules),
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        let text = String::from_utf8(log.into_inner()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        text.lines()
            .find(|l| l.contains("\"event\":\"walk\""))
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn the_walk_passes_its_rules_look_to_the_slow_pass() {
        let own = crate::lookprint::look_print(true, true, Some("[[],0]"), false);
        let same = walk_with_look_keep("same", &own);
        assert!(
            same.contains("\"cached\":1") && same.contains("\"checked\":0"),
            "{same}"
        );
        let other = walk_with_look_keep("other", "not-this-look");
        assert!(
            other.contains("\"cached\":0") && other.contains("\"checked\":1"),
            "{other}"
        );
    }
}
